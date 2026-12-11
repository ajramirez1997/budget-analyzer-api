use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};

use crate::{config::Settings, errors::AppError};

/// Sends the password-reset email containing a one-time link that expires in 30
/// minutes.
pub async fn send_password_reset(
    settings: &Settings,
    recipient: &str,
    token: &str,
) -> Result<(), AppError> {
    let link = frontend_link(settings, "reset-password", token)?;
    send(
        settings,
        recipient,
        "Reset your password",
        &format!(
            "We received a request to reset your password. Choose a new password here:\n\n{link}\n\nThis link expires in 30 minutes. If you did not request this, you can ignore this email."
        ),
    )
    .await
}

/// Sends the email-verification email containing a one-time link that expires in
/// 24 hours.
pub async fn send_email_verification(
    settings: &Settings,
    recipient: &str,
    token: &str,
) -> Result<(), AppError> {
    let link = frontend_link(settings, "verify-email", token)?;
    send(
        settings,
        recipient,
        "Verify your email address",
        &format!(
            "Confirm your email address using this link:\n\n{link}\n\nThis link expires in 24 hours."
        ),
    )
    .await
}

/// Builds a `{origin}/{path}?token=...` link from the first configured CORS
/// origin; `ServiceUnavailable` when none is set.
fn frontend_link(settings: &Settings, path: &str, token: &str) -> Result<String, AppError> {
    let origin = settings
        .cors_origins
        .first()
        .and_then(|origin| origin.to_str().ok())
        .ok_or(AppError::ServiceUnavailable)?;
    Ok(format!("{origin}/{path}?token={token}"))
}

/// Sends the recurring-expense reminder. Failures are logged and swallowed by
/// the caller: the in-app reminder is already recorded, so a missed email must
/// never break the scheduler.
pub async fn send_recurring_reminder(
    settings: &Settings,
    recipient: &str,
    user_name: &str,
    rule_name: &str,
    amount: &str,
    due_date: &time::Date,
    kind: &str,
) {
    let subject = if kind == "due" {
        format!("Due today: {rule_name}")
    } else {
        format!("Coming up: {rule_name}")
    };
    let timing = if kind == "due" {
        "is due today"
    } else {
        "is due in the next few days"
    };
    let body = format!(
        "Hi {user_name},\n\nYour recurring expense \"{rule_name}\" ({amount}) {timing} \
         ({}-{:02}-{:02}).\nIt will be recorded automatically in Budget Analyzer.\n\n\
         You can pause or skip this recurring rule any time in the app.",
        due_date.year(),
        u8::from(due_date.month()),
        due_date.day()
    );

    if let Err(error) = send(settings, recipient, &subject, &body).await {
        tracing::warn!(error = %error, "recurring reminder email not delivered");
    }
}

/// Delivers an email over SMTP, using implicit TLS on port 465 and STARTTLS
/// otherwise; `ServiceUnavailable` when SMTP is not configured or delivery fails.
async fn send(
    settings: &Settings,
    recipient: &str,
    subject: &str,
    body: &str,
) -> Result<(), AppError> {
    let smtp = settings.smtp.as_ref().ok_or(AppError::ServiceUnavailable)?;
    let from = smtp.from_email.parse().map_err(|error| {
        tracing::error!(error = %error, "invalid SMTP sender address");
        AppError::Internal
    })?;
    let to = recipient.parse().map_err(|error| {
        tracing::error!(error = %error, "invalid email recipient address");
        AppError::Internal
    })?;
    let message = Message::builder()
        .from(from)
        .to(to)
        .subject(subject)
        .body(body.to_owned())
        .map_err(|error| {
            tracing::error!(error = %error, "failed to build email message");
            AppError::Internal
        })?;

    // Port 465 uses implicit TLS, while 587 (and others) start in plaintext and
    // upgrade via STARTTLS. Using `relay` for 587 fails the handshake with
    // "received corrupt message of type InvalidContentType".
    let builder = if smtp.port == 465 {
        AsyncSmtpTransport::<Tokio1Executor>::relay(&smtp.host)
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&smtp.host)
    };
    let transport = builder
        .map_err(|error| {
            tracing::error!(error = %error, "invalid SMTP relay configuration");
            AppError::ServiceUnavailable
        })?
        .port(smtp.port)
        .credentials(Credentials::new(
            smtp.username.clone(),
            smtp.password.clone(),
        ))
        .build();

    transport.send(message).await.map_err(|error| {
        tracing::error!(error = %error, "SMTP email delivery failed");
        AppError::ServiceUnavailable
    })?;
    Ok(())
}
