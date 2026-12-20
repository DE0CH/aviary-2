use std::path::PathBuf;

use async_trait::async_trait;
use aws_sdk_s3::primitives::ByteStream;
use bytes::Bytes;
use uuid::Uuid;

#[async_trait]
pub trait StateStore: Send + Sync {
    async fn put(&self, conversation_id: Uuid, data: Bytes) -> anyhow::Result<String>;
    async fn get(&self, conversation_id: Uuid) -> anyhow::Result<Option<Bytes>>;
    async fn exists(&self, conversation_id: Uuid) -> anyhow::Result<bool>;
}

/// AWS S3 externalized workspace & harness session snapshot store (`ap-southeast-1`).
pub struct AwsS3StateStore {
    client: aws_sdk_s3::Client,
    bucket: String,
    prefix: String,
}

impl AwsS3StateStore {
    pub async fn new(bucket: String, prefix: String) -> Self {
        let aws_cfg = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let client = aws_sdk_s3::Client::new(&aws_cfg);
        Self {
            client,
            bucket,
            prefix,
        }
    }

    fn key(&self, conversation_id: Uuid) -> String {
        format!(
            "{}/conversations/{}/state.tar.gz",
            self.prefix.trim_matches('/'),
            conversation_id
        )
    }
}

#[async_trait]
impl StateStore for AwsS3StateStore {
    async fn put(&self, conversation_id: Uuid, data: Bytes) -> anyhow::Result<String> {
        let key = self.key(conversation_id);
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(&key)
            .content_type("application/gzip")
            .body(ByteStream::from(data))
            .send()
            .await?;
        Ok(format!("s3://{}/{}", self.bucket, key))
    }

    async fn get(&self, conversation_id: Uuid) -> anyhow::Result<Option<Bytes>> {
        let key = self.key(conversation_id);
        match self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(&key)
            .send()
            .await
        {
            Ok(resp) => {
                let bytes = resp.body.collect().await?.into_bytes();
                Ok(Some(bytes))
            }
            Err(e) => {
                let svc_err = e.into_service_error();
                if svc_err.is_no_such_key() {
                    Ok(None)
                } else {
                    Err(svc_err.into())
                }
            }
        }
    }

    async fn exists(&self, conversation_id: Uuid) -> anyhow::Result<bool> {
        let key = self.key(conversation_id);
        match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(&key)
            .send()
            .await
        {
            Ok(_) => Ok(true),
            Err(_) => Ok(false),
        }
    }
}

/// Local filesystem state store for local dev and E2E tests.
pub struct LocalDirStateStore {
    root: PathBuf,
}

impl LocalDirStateStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn path(&self, conversation_id: Uuid) -> PathBuf {
        self.root.join(format!("{conversation_id}.tar.gz"))
    }
}

#[async_trait]
impl StateStore for LocalDirStateStore {
    async fn put(&self, conversation_id: Uuid, data: Bytes) -> anyhow::Result<String> {
        tokio::fs::create_dir_all(&self.root).await?;
        let p = self.path(conversation_id);
        tokio::fs::write(&p, &data).await?;
        Ok(format!("file://{}", p.display()))
    }

    async fn get(&self, conversation_id: Uuid) -> anyhow::Result<Option<Bytes>> {
        let p = self.path(conversation_id);
        match tokio::fs::read(&p).await {
            Ok(b) => Ok(Some(Bytes::from(b))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    async fn exists(&self, conversation_id: Uuid) -> anyhow::Result<bool> {
        Ok(tokio::fs::try_exists(self.path(conversation_id))
            .await
            .unwrap_or(false))
    }
}
