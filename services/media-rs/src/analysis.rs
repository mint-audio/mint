use std::{fs::File, os::unix::fs::FileExt, os::unix::fs::MetadataExt, sync::Arc, time::Duration};

use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::time::{timeout_at, Instant};
use tonic::Status;

use crate::{
    file_error, files,
    proto::{
        analysis_original_response::Part, AnalysisOriginalFingerprint, AnalysisOriginalResponse,
    },
};

const MAX_SIZE: u64 = 2 * 1024 * 1024 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

impl Identity {
    fn from_file(file: &File) -> Result<Self, Status> {
        let m = file.metadata().map_err(file_error)?;
        if !m.is_file() || m.len() == 0 || m.len() > MAX_SIZE {
            return Err(Status::failed_precondition(
                "invalid analysis original size or type",
            ));
        }
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        })
    }

    fn fingerprint(&self) -> AnalysisOriginalFingerprint {
        let mut identity_token = Vec::with_capacity(33);
        identity_token.push(1);
        identity_token.extend_from_slice(&self.dev.to_be_bytes());
        identity_token.extend_from_slice(&self.ino.to_be_bytes());
        identity_token.extend_from_slice(&self.ctime.to_be_bytes());
        identity_token.extend_from_slice(&self.ctime_nsec.to_be_bytes());
        AnalysisOriginalFingerprint {
            size_bytes: self.size,
            mtime_seconds: self.mtime,
            mtime_nanos: self.mtime_nsec as u32,
            mtime_ms: self.mtime as f64 * 1000.0 + self.mtime_nsec as f64 / 1_000_000.0,
            identity_token,
        }
    }
}

fn deadline(total: Instant) -> Instant {
    total.min(Instant::now() + IDLE_TIMEOUT)
}

async fn blocking<T: Send + 'static>(
    permit: Arc<OwnedSemaphorePermit>,
    total: Instant,
    f: impl FnOnce() -> Result<T, Status> + Send + 'static,
) -> Result<T, Status> {
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    });
    timeout_at(deadline(total), task)
        .await
        .map_err(|_| Status::deadline_exceeded("analysis media operation timed out"))?
        .map_err(|_| Status::internal("analysis media operation failed"))?
}

async fn open(
    root: files::Root,
    id: String,
    permit: Arc<OwnedSemaphorePermit>,
    total: Instant,
) -> Result<(Arc<File>, Identity), Status> {
    blocking(permit, total, move || {
        let (file, _) = root.file(&id).map_err(file_error)?;
        let identity = Identity::from_file(&file)?;
        Ok((Arc::new(file), identity))
    })
    .await
}

pub async fn inspect(
    root: files::Root,
    id: String,
    permit: OwnedSemaphorePermit,
) -> Result<AnalysisOriginalFingerprint, Status> {
    let (_, identity) = open(root, id, Arc::new(permit), Instant::now() + IDLE_TIMEOUT).await?;
    Ok(identity.fingerprint())
}

pub fn stream(
    root: files::Root,
    id: String,
    permit: OwnedSemaphorePermit,
) -> impl tokio_stream::Stream<Item = Result<AnalysisOriginalResponse, Status>> + Send + 'static {
    let (tx, mut rx) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        let permit = Arc::new(permit);
        let total = Instant::now() + TOTAL_TIMEOUT;
        let result = async {
            let (file, identity) = open(root, id, permit.clone(), total).await?;
            send(
                &tx,
                AnalysisOriginalResponse {
                    part: Some(Part::Header(identity.fingerprint())),
                },
                total,
            )
            .await?;
            let mut offset = 0;
            while offset < identity.size {
                let file = file.clone();
                let count = (identity.size - offset).min(64 * 1024) as usize;
                let data = blocking(permit.clone(), total, move || {
                    let mut data = vec![0; count];
                    let count = file.read_at(&mut data, offset).map_err(file_error)?;
                    data.truncate(count);
                    Ok(data)
                })
                .await?;
                if data.is_empty() {
                    return Err(Status::data_loss(
                        "analysis original changed during transfer",
                    ));
                }
                offset += data.len() as u64;
                send(
                    &tx,
                    AnalysisOriginalResponse {
                        part: Some(Part::Data(data)),
                    },
                    total,
                )
                .await?;
            }
            let current = blocking(permit.clone(), total, move || {
                Identity::from_file(&file).map_err(|_| {
                    Status::data_loss("analysis original changed or cannot be rechecked")
                })
            })
            .await?;
            if identity != current {
                return Err(Status::data_loss(
                    "analysis original changed during transfer",
                ));
            }
            Ok(())
        };
        tokio::select! {
            result = result => result,
            _ = tx.closed() => Ok(()),
        }
    });
    async_stream::try_stream! {
        while let Some(message) = rx.recv().await {
            yield message;
        }
        task.await.map_err(|_| Status::internal("analysis media stream failed"))??;
    }
}

async fn send(
    tx: &mpsc::Sender<AnalysisOriginalResponse>,
    message: AnalysisOriginalResponse,
    total: Instant,
) -> Result<(), Status> {
    timeout_at(deadline(total), tx.send(message))
        .await
        .map_err(|_| Status::deadline_exceeded("analysis media delivery timed out"))?
        .map_err(|_| Status::cancelled("analysis media client disconnected"))
}
