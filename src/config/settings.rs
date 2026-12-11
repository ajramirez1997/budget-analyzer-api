use anyhow::{Context, Result, bail};
use axum::http::HeaderValue;
use std::{env, net::SocketAddr, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Development,
    Test,
    Production,
}

impl Environment {
    /// Parses the `APP_ENV` value, rejecting anything but the three known names.
    fn parse(value: &str) -> Result<Self> {
        match value {
            "development" => Ok(Self::Development),
            "test" => Ok(Self::Test),
            "production" => Ok(Self::Production),
            _ => bail!("APP_ENV must be development, test, or production"),
        }
    }

    /// Returns true only for the production environment, which enables the
    /// stricter cookie, CORS, and migration defaults.
    pub fn is_production(self) -> bool {
        self == Self::Production
    }
}

impl std::fmt::Display for Environment {
    /// Renders the environment as its lowercase configuration name.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Development => "development",
            Self::Test => "test",
            Self::Production => "production",
        })
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub environment: Environment,
    pub host: String,
    pub port: u16,
    pub log_level: String,
    pub database_url: String,
    pub database_max_connections: u32,
    pub cors_origins: Vec<HeaderValue>,
    pub run_migrations: bool,
    pub migrations_dir: String,
    pub auth_rate_limit_per_minute: u32,
    pub smtp: Option<SmtpSettings>,
}

#[derive(Clone, Debug)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub from_email: String,
}

impl Settings {
    /// Loads and validates every runtime setting from the environment.
    ///
    /// Applies development defaults (local CORS origin, migrations enabled),
    /// enforces production invariants (explicit HTTPS origins, non-empty
    /// database URL), requires the five SMTP variables to be set together,
    /// and fails fast on an unusable bind address or log filter.
    pub fn from_env() -> Result<Self> {
        let environment =
            Environment::parse(&env::var("APP_ENV").unwrap_or_else(|_| "development".to_owned()))?;
        let host = env::var("APP_HOST").unwrap_or_else(|_| "127.0.0.1".to_owned());
        let port = parse_env("APP_PORT", 3000_u16)?;
        let log_level = env::var("LOG_LEVEL").unwrap_or_else(|_| "info".to_owned());
        let database_url = env::var("DATABASE_URL").context("DATABASE_URL must be configured")?;
        if database_url.trim().is_empty() {
            bail!("DATABASE_URL must not be empty");
        }
        let database_max_connections = parse_env("DATABASE_MAX_CONNECTIONS", 10_u32)?;
        if database_max_connections == 0 {
            bail!("DATABASE_MAX_CONNECTIONS must be greater than zero");
        }
        let origins = env::var("CORS_ORIGINS").unwrap_or_else(|_| {
            if environment.is_production() {
                String::new()
            } else {
                "http://localhost:5173".to_owned()
            }
        });
        let cors_origins = parse_cors_origins(&origins, environment)?;
        let run_migrations = parse_env("RUN_MIGRATIONS", !environment.is_production())?;
        let migrations_dir =
            env::var("MIGRATIONS_DIR").unwrap_or_else(|_| "./migrations".to_owned());
        let auth_rate_limit_per_minute = parse_env("AUTH_RATE_LIMIT_PER_MINUTE", 20_u32)?;
        if auth_rate_limit_per_minute == 0 {
            bail!("AUTH_RATE_LIMIT_PER_MINUTE must be greater than zero");
        }
        let smtp = smtp_settings()?;

        let settings = Self {
            environment,
            host,
            port,
            log_level,
            database_url,
            database_max_connections,
            cors_origins,
            run_migrations,
            migrations_dir,
            auth_rate_limit_per_minute,
            smtp,
        };
        settings.bind_address()?;
        tracing_subscriber::EnvFilter::try_new(&settings.log_level)
            .context("LOG_LEVEL is not a valid tracing filter")?;

        Ok(settings)
    }

    /// Combines the configured host and port into the address to bind.
    pub fn bind_address(&self) -> Result<SocketAddr> {
        SocketAddr::from_str(&format!("{}:{}", self.host, self.port))
            .context("APP_HOST and APP_PORT must form a valid socket address")
    }
}

/// Reads the optional SMTP configuration.
///
/// Returns `None` when none of the SMTP variables are set, and fails when
/// only some of them are present, because partially configured email delivery
/// would silently drop verification and reset messages.
fn smtp_settings() -> Result<Option<SmtpSettings>> {
    let host = optional_env("SMTP_HOST")?;
    let port = optional_env("SMTP_PORT")?;
    let username = optional_env("SMTP_USERNAME")?;
    let password = optional_env("SMTP_PASSWORD")?;
    let from_email = optional_env("SMTP_FROM_EMAIL")?;
    let values = [&host, &port, &username, &password, &from_email];

    if values.iter().all(|value| value.is_none()) {
        return Ok(None);
    }

    if values.iter().any(|value| value.is_none()) {
        bail!(
            "SMTP_HOST, SMTP_PORT, SMTP_USERNAME, SMTP_PASSWORD, and SMTP_FROM_EMAIL must all be configured together"
        );
    }

    let port = port
        .expect("SMTP_PORT was checked above")
        .parse::<u16>()
        .context("SMTP_PORT must be a valid port number")?;
    if port == 0 {
        bail!("SMTP_PORT must be greater than zero");
    }

    Ok(Some(SmtpSettings {
        host: host.expect("SMTP_HOST was checked above"),
        port,
        username: username.expect("SMTP_USERNAME was checked above"),
        password: password.expect("SMTP_PASSWORD was checked above"),
        from_email: from_email.expect("SMTP_FROM_EMAIL was checked above"),
    }))
}

/// Reads an environment variable, treating unset and blank values as absent.
fn optional_env(key: &str) -> Result<Option<String>> {
    match env::var(key) {
        Ok(value) if value.trim().is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("failed to read {key}")),
    }
}

/// Parses and validates the comma-separated `CORS_ORIGINS` list.
///
/// Production requires at least one explicit HTTPS origin. Wildcards,
/// credential-bearing URLs, paths, query strings, and trailing slashes are
/// rejected so the allowlist stays exact, which the credentialed CORS policy
/// relies on.
fn parse_cors_origins(value: &str, environment: Environment) -> Result<Vec<HeaderValue>> {
    let origins = value
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .collect::<Vec<_>>();
    if environment.is_production() && origins.is_empty() {
        bail!("CORS_ORIGINS must be configured in production");
    }

    origins
        .into_iter()
        .map(|origin| {
            let uri = origin
                .parse::<axum::http::Uri>()
                .with_context(|| format!("invalid CORS origin: {origin}"))?;
            if origin == "*"
                || !matches!(uri.scheme_str(), Some("https" | "http"))
                || uri.authority().is_none()
                || uri
                    .authority()
                    .is_some_and(|authority| authority.as_str().contains('@'))
                || uri.path() != "/"
                || origin.ends_with('/')
                || uri.query().is_some()
                || (environment.is_production() && uri.scheme_str() != Some("https"))
            {
                bail!(
                    "CORS_ORIGINS must contain explicit HTTP(S) origins without credentials, paths, or wildcards; production requires HTTPS"
                );
            }
            HeaderValue::from_str(origin)
                .with_context(|| format!("invalid CORS origin header: {origin}"))
        })
        .collect()
}

/// Parses a typed environment variable, falling back to the given default
/// when the variable is unset.
fn parse_env<T>(key: &str, default: T) -> Result<T>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    match env::var(key) {
        Ok(value) => value
            .parse()
            .with_context(|| format!("{key} must have a valid value")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error).with_context(|| format!("failed to read {key}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// CORS origins must be explicit, path-free, and HTTPS in production.
    fn cors_origins_are_exact_and_production_requires_https() {
        assert!(parse_cors_origins("http://localhost:5173", Environment::Development).is_ok());
        assert!(parse_cors_origins("https://app.example.com", Environment::Production).is_ok());
        assert!(parse_cors_origins("http://app.example.com", Environment::Production).is_err());
        assert!(parse_cors_origins("https://app.example.com/", Environment::Production).is_err());
        assert!(parse_cors_origins("*", Environment::Development).is_err());
        assert!(parse_cors_origins("", Environment::Production).is_err());
    }
}
