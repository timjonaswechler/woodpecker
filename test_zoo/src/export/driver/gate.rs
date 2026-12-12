//! Fault reader delegates unchanged bytes; only the selected real required read is gated/failed.
use bevy::asset::io::{
    AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, Reader, file::FileAssetReader,
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[derive(Clone)]
pub(super) struct Gate {
    pub fault: String,
    pub started: Arc<AtomicBool>,
    pub release: async_channel::Sender<()>,
    receiver: async_channel::Receiver<()>,
}
impl Gate {
    pub fn new(fault: &str) -> Self {
        let (release, receiver) = async_channel::bounded(1);
        Self {
            fault: fault.into(),
            started: Arc::new(AtomicBool::new(false)),
            release,
            receiver,
        }
    }
    pub fn source(&self) -> Option<AssetSourceBuilder> {
        if !self.fault.starts_with("image-") && !self.fault.starts_with("font-") {
            return None;
        }
        let gate = self.clone();
        Some(AssetSourceBuilder::new(move || {
            Box::new(Gated {
                inner: FileAssetReader::new(test_app::ASSET_DIR),
                gate: gate.clone(),
            })
        }))
    }
}
struct Gated {
    inner: FileAssetReader,
    gate: Gate,
}
impl AssetReader for Gated {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let wanted = if self.gate.fault.starts_with("font-") {
            Path::new("fonts/Barlow-Regular.ttf")
        } else {
            Path::new("ui/stations/scanner_ready.png")
        };
        if path == wanted {
            self.gate.started.store(true, Ordering::SeqCst);
            crate::export::clock::trace(
                "asset_reader_blocked",
                serde_json::json!({"path":path,"fault":self.gate.fault}),
            );
            if self.gate.fault.ends_with("missing") {
                return Err(AssetReaderError::NotFound(path.to_owned()));
            }
            self.gate
                .receiver
                .recv()
                .await
                .map_err(|_| AssetReaderError::NotFound(path.to_owned()))?;
        }
        self.inner.read(path).await
    }
    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        self.inner.read_meta(path).await
    }
    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        self.inner.read_directory(path).await
    }
    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        self.inner.is_directory(path).await
    }
}
