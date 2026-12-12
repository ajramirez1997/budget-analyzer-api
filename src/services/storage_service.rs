//! Receipt file storage.
//!
//! `STORAGE_PROVIDER` selects the backend:
//! - `local` (default) — files under `STORAGE_ROOT` (default `storage/`), the
//!   development setup with no external dependencies.
//! - `s3` — any S3-compatible bucket (AWS S3, Cloudflare R2, Backblaze B2)
//!   via `S3_*` env vars, so production can swap storage without code changes.

use std::env;
use std::path::PathBuf;

use async_trait::async_trait;
use object_store::ObjectStoreExt;

use crate::errors::AppError;

const DEFAULT_STORAGE_ROOT: &str = "storage";

#[async_trait]
pub trait StorageProvider: Send + Sync {
    /// Stores the file under `key`, creating any missing parent structure.
    async fn put(&self, key: &str, data: &[u8]) -> Result<(), AppError>;

    /// Returns the stored bytes; a missing object is `AppError::NotFound`.
    async fn get(&self, key: &str) -> Result<Vec<u8>, AppError>;

    /// Deletes the object; deleting a missing object succeeds (idempotent).
    async fn delete(&self, key: &str) -> Result<(), AppError>;
}

/// Disk-backed storage for development: files under `STORAGE_ROOT` (default
/// `storage/`), mirroring the historical `storage/<key>` layout.
#[derive(Debug, Clone)]
pub struct LocalStorageProvider {
    root: PathBuf,
}

impl LocalStorageProvider {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        Self::new(env::var("STORAGE_ROOT").unwrap_or_else(|_| DEFAULT_STORAGE_ROOT.to_string()))
    }

    fn path(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }
}

#[async_trait]
impl StorageProvider for LocalStorageProvider {
    async fn put(&self, key: &str, data: &[u8]) -> Result<(), AppError> {
        let path = self.path(key);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|error| {
                tracing::error!(%error, key, "local storage put failed (mkdir)");
                AppError::Internal
            })?;
        }
        tokio::fs::write(&path, data).await.map_err(|error| {
            tracing::error!(%error, key, "local storage put failed");
            AppError::Internal
        })
    }

    async fn get(&self, key: &str) -> Result<Vec<u8>, AppError> {
        tokio::fs::read(self.path(key)).await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                AppError::NotFound
            } else {
                tracing::error!(%error, key, "local storage get failed");
                AppError::Internal
            }
        })
    }

    async fn delete(&self, key: &str) -> Result<(), AppError> {
        match tokio::fs::remove_file(self.path(key)).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                tracing::error!(%error, key, "local storage delete failed");
                Err(AppError::Internal)
            }
        }
    }
}

/// S3-compatible storage (AWS S3, Cloudflare R2, Backblaze B2). Configured via
/// `S3_BUCKET`, `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY`, `S3_REGION`
/// (default `auto`, right for R2), and optional `S3_ENDPOINT_URL` for non-AWS
/// endpoints (path-style addressing is used automatically there).
pub struct S3StorageProvider {
    store: std::sync::Arc<dyn object_store::ObjectStore>,
}

impl S3StorageProvider {
    pub fn from_env() -> Result<Self, AppError> {
        let missing = |name: &str| {
            tracing::error!(env = name, "STORAGE_PROVIDER=s3 requires this variable");
            AppError::Internal
        };
        let trimmed = |name: &str| {
            env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };

        let bucket = trimmed("S3_BUCKET").ok_or_else(|| missing("S3_BUCKET"))?;
        let access_key = trimmed("S3_ACCESS_KEY_ID").ok_or_else(|| missing("S3_ACCESS_KEY_ID"))?;
        let secret_key =
            trimmed("S3_SECRET_ACCESS_KEY").ok_or_else(|| missing("S3_SECRET_ACCESS_KEY"))?;
        let region = trimmed("S3_REGION").unwrap_or_else(|| "auto".to_owned());

        let mut builder = object_store::aws::AmazonS3Builder::new()
            .with_bucket_name(&bucket)
            .with_access_key_id(&access_key)
            .with_secret_access_key(&secret_key)
            .with_region(&region);

        if let Some(endpoint) = trimmed("S3_ENDPOINT_URL") {
            builder = builder.with_endpoint(&endpoint);
            if endpoint.starts_with("http://") {
                builder = builder.with_allow_http(true);
            }
        }

        let store = builder.build().map_err(|error| {
            tracing::error!(%error, "s3 storage configuration failed");
            AppError::Internal
        })?;

        Ok(Self {
            store: std::sync::Arc::new(store),
        })
    }

    fn location(&self, key: &str) -> object_store::path::Path {
        object_store::path::Path::from(key)
    }
}

#[async_trait]
impl StorageProvider for S3StorageProvider {
    async fn put(&self, key: &str, data: &[u8]) -> Result<(), AppError> {
        self.store
            .put(
                &self.location(key),
                object_store::PutPayload::from(bytes::Bytes::copy_from_slice(data)),
            )
            .await
            .map(|_| ())
            .map_err(|error| {
                tracing::error!(%error, key, "s3 storage put failed");
                AppError::Internal
            })
    }

    async fn get(&self, key: &str) -> Result<Vec<u8>, AppError> {
        match self.store.get(&self.location(key)).await {
            Ok(result) => {
                let bytes = result.bytes().await.map_err(|error| {
                    tracing::error!(%error, key, "s3 storage read failed");
                    AppError::Internal
                })?;
                Ok(bytes.to_vec())
            }
            Err(error) => {
                if matches!(error, object_store::Error::NotFound { .. }) {
                    return Err(AppError::NotFound);
                }
                tracing::error!(%error, key, "s3 storage get failed");
                Err(AppError::Internal)
            }
        }
    }

    async fn delete(&self, key: &str) -> Result<(), AppError> {
        self.store
            .delete(&self.location(key))
            .await
            .map_err(|error| {
                if matches!(error, object_store::Error::NotFound { .. }) {
                    return AppError::NotFound;
                }
                tracing::error!(%error, key, "s3 storage delete failed");
                AppError::Internal
            })
    }
}

/// Builds the storage provider from `STORAGE_PROVIDER` (default `local`).
pub fn storage_provider() -> Result<Box<dyn StorageProvider>, AppError> {
    storage_provider_named(&env::var("STORAGE_PROVIDER").unwrap_or_else(|_| "local".to_owned()))
}

/// Dispatches on the provider name; separated from env reading so it is
/// directly testable.
pub fn storage_provider_named(name: &str) -> Result<Box<dyn StorageProvider>, AppError> {
    match name.trim().to_lowercase().as_str() {
        "local" => Ok(Box::new(LocalStorageProvider::from_env())),
        "s3" => Ok(Box::new(S3StorageProvider::from_env()?)),
        other => {
            tracing::error!(provider = other, "unknown STORAGE_PROVIDER");
            Err(AppError::Internal)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_storage_roundtrip() {
        let root = std::env::temp_dir().join(format!("storage-test-{}", uuid::Uuid::new_v4()));
        let provider = LocalStorageProvider::new(&root);
        let key = "receipts/user/file.jpg";

        provider.put(key, b"jpeg-bytes").await.unwrap();
        assert_eq!(provider.get(key).await.unwrap(), b"jpeg-bytes");

        provider.delete(key).await.unwrap();
        assert!(matches!(provider.get(key).await, Err(AppError::NotFound)));

        // Deleting a missing object succeeds.
        provider.delete(key).await.unwrap();

        tokio::fs::remove_dir_all(&root).await.unwrap();
    }

    #[test]
    fn local_storage_provider_is_the_default_name() {
        assert!(storage_provider_named("local").is_ok());
        assert!(storage_provider_named(" LOCAL ").is_ok());
    }

    #[test]
    fn unknown_storage_provider_is_rejected() {
        assert!(storage_provider_named("ftp").is_err());
    }
}
