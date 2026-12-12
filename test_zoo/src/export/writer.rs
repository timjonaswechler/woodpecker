//! Serial encoder. Production joins are enclosed by the actual CLI process owner.
use super::{Deadline, Token, clock};
use crate::bootstrap::{
    Failure,
    root::{
        ClaimedRoot,
        publication::{FileAck, Publication, Stage},
    },
};
use image::{ImageEncoder, codecs::png::PngEncoder};
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Instant,
};
#[derive(Clone, Default)]
pub struct Control {
    first: Arc<OnceLock<Failure>>,
    stopped: Arc<AtomicBool>,
    active: Arc<Mutex<Option<Token>>>,
    closing: Arc<AtomicU64>,
    process: Arc<AtomicBool>,
    pipe: Arc<Mutex<Vec<u8>>>,
}
impl Control {
    pub(crate) fn for_process() -> Self {
        let s = Self::default();
        s.process.store(true, Ordering::SeqCst);
        s
    }
    fn set_closing(&self, d: u64) {
        let mut old = self.closing.load(Ordering::SeqCst);
        loop {
            if old != 0 && old <= d {
                return;
            }
            match self
                .closing
                .compare_exchange(old, d, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return,
                Err(n) => old = n,
            }
        }
    }
    pub fn begin_cleanup(&self) -> u64 {
        if self
            .closing
            .compare_exchange(
                0,
                clock::now() + 10_000_000_000,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
            && self.process.load(Ordering::SeqCst)
        {
            clock::trace(
                "closing",
                serde_json::json!({"deadline_ns":self.cleanup_deadline(),"error":self.failure()}),
            );
        }
        self.cleanup_deadline()
    }
    pub fn cleanup_deadline(&self) -> u64 {
        self.closing.load(Ordering::SeqCst)
    }
    pub fn cleanup_remaining(&self) -> Result<std::time::Duration, Failure> {
        clock::remaining(self.begin_cleanup())
    }
    fn poll_process(&self) {
        if !self.process.load(Ordering::SeqCst) {
            return;
        }
        let mut bytes = self.pipe.lock().unwrap_or_else(|p| p.into_inner());
        let mut eof = false;
        loop {
            let mut data = [0u8; 1024];
            let n = unsafe { libc::read(0, data.as_mut_ptr().cast(), data.len()) };
            if n > 0 {
                bytes.extend_from_slice(&data[..n as usize]);
                if bytes.len() > 8192 {
                    self.fail(Failure::new("zoo_process_io", "parent command too large"));
                    break;
                }
            } else {
                eof = n == 0;
                break;
            }
        }
        if let Some(end) = bytes.iter().position(|b| *b == b'\n') {
            let line = bytes.drain(..=end).collect::<Vec<_>>();
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&line) {
                if let Some(d) = v["deadline_ns"].as_u64() {
                    self.set_closing(d);
                }
                if let Some(code) = v["error"]["code"].as_str() {
                    let code = match code {
                        "zoo_capture_timeout" => "zoo_capture_timeout",
                        "zoo_cancelled" => "zoo_cancelled",
                        _ => "zoo_process_io",
                    };
                    self.fail(Failure::new(
                        code,
                        v["error"]["detail"].as_str().unwrap_or("parent terminal"),
                    ));
                }
            } else {
                self.fail(Failure::new("zoo_process_io", "invalid parent command"));
            }
        }
        if eof && self.cleanup_deadline() == 0 {
            self.fail(Failure::new("zoo_cancelled", "owned parent pipe closed"));
        }
        let sig = clock::SIGNAL.load(Ordering::SeqCst);
        if sig != 0 && !self.stopped.load(Ordering::SeqCst) {
            self.fail(Failure::new("zoo_cancelled", format!("signal {sig}")));
        }
    }
    pub fn activate(&self, token: &Token) -> Result<(), Failure> {
        token.shot.validate()?;
        self.check_terminal()?;
        *self
            .active
            .lock()
            .map_err(|_| Failure::new("zoo_writer_failed", "active lock poisoned"))? =
            Some(token.clone());
        Ok(())
    }
    pub fn fail(&self, error: Failure) {
        let _ = self.first.set(error);
        self.stopped.store(true, Ordering::SeqCst);
        self.begin_cleanup();
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.begin_cleanup();
    }
    pub fn failure(&self) -> Option<Failure> {
        self.first.get().cloned()
    }
    pub fn check_terminal(&self) -> Result<(), Failure> {
        self.poll_process();
        if let Some(e) = self.failure() {
            return Err(e);
        }
        if self.stopped.load(Ordering::SeqCst) {
            return Err(Failure::new("zoo_cancelled", "intake closed"));
        }
        Ok(())
    }
    pub(crate) fn check(&self, token: &Token, deadline: &Deadline) -> Result<(), Failure> {
        self.check_terminal()?;
        deadline.check(Instant::now())?;
        if self
            .active
            .lock()
            .map_err(|_| Failure::new("zoo_writer_failed", "active lock poisoned"))?
            .as_ref()
            != Some(token)
        {
            return Err(Failure::new(
                "zoo_capture_correlation",
                "writer token is not active",
            ));
        }
        Ok(())
    }
}
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub padded_row_bytes: usize,
    pub rgba: Vec<u8>,
}
impl Pixels {
    pub fn encode_rgb8(&self) -> Result<Vec<u8>, Failure> {
        if self.width != 1440
            || self.height != 900
            || self.padded_row_bytes < 5760
            || !self.padded_row_bytes.is_multiple_of(256)
            || self.padded_row_bytes.checked_mul(900) != Some(self.rgba.len())
        {
            return Err(Failure::new(
                "zoo_encode_failed",
                "RGBA8 dimensions, alignment or byte length mismatch",
            ));
        }
        let mut rgb = Vec::with_capacity(1440 * 900 * 3);
        for row in self.rgba.chunks_exact(self.padded_row_bytes) {
            for p in row[..5760].as_chunks::<4>().0 {
                rgb.extend_from_slice(&p[..3]);
            }
        }
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgb, 1440, 900, image::ExtendedColorType::Rgb8)
            .map_err(|e| Failure::new("zoo_encode_failed", e))?;
        Ok(png)
    }
}
pub type StageObserver = Arc<dyn Fn(&Stage) -> Result<(), Failure> + Send + Sync>;
pub type CommitObserver = Arc<dyn Fn() -> Result<(), Failure> + Send + Sync>;
pub type PublishedObserver = Arc<dyn Fn(&FileAck) + Send + Sync>;
pub type TailObserver = Arc<dyn Fn() + Send + Sync>;
#[derive(Default)]
pub struct Observers {
    pub commit: Option<CommitObserver>,
    pub published: Option<PublishedObserver>,
    pub staged: Option<StageObserver>,
    pub tls_tail: Option<TailObserver>,
}
struct Tail(Option<TailObserver>);
impl Drop for Tail {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h();
        }
    }
}
thread_local! {static TAIL:RefCell<Option<Tail>>=const{RefCell::new(None)};}
struct Job {
    token: Token,
    origin: Instant,
    pixels: Pixels,
}
#[derive(serde::Serialize)]
pub struct Receipt {
    pub token: Token,
    pub result: Result<FileAck, Failure>,
    pub published_ns: u64,
}
pub struct Joined {
    pub publication: Publication,
    pub receipts: Vec<Receipt>,
    pub join_error: Option<Failure>,
}
pub struct Writer {
    control: Control,
    sender: Option<mpsc::SyncSender<Job>>,
    receiver: mpsc::Receiver<Receipt>,
    handle: Option<JoinHandle<()>>,
    publication: Option<Arc<Mutex<Publication>>>,
    inflight: bool,
}
impl Writer {
    pub fn start(
        root: ClaimedRoot,
        control: Control,
        observers: Observers,
    ) -> Result<Self, Failure> {
        let publication = Arc::new(Mutex::new(Publication::new(root)?));
        let shared = publication.clone();
        let (sender, jobs) = mpsc::sync_channel::<Job>(1);
        let (receipts, receiver) = mpsc::channel();
        let status = control.clone();
        let handle = thread::Builder::new()
            .name("zoo-png-writer".into())
            .spawn(move || {
                TAIL.with(|t| *t.borrow_mut() = Some(Tail(observers.tls_tail)));
                while let Ok(job) = jobs.recv() {
                    let deadline = Deadline::at(job.origin);
                    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        status.check(&job.token, &deadline)?;
                        let png = job.pixels.encode_rgb8()?;
                        status.check(&job.token, &deadline)?;
                        shared
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .publish_at_commit(
                                &job.token.shot.filename,
                                &png,
                                || status.check(&job.token, &deadline),
                                |stage| {
                                    if let Some(h) = &observers.staged {
                                        h(stage)
                                    } else {
                                        Ok(())
                                    }
                                },
                                || {
                                    if let Some(h) = &observers.commit {
                                        h()
                                    } else {
                                        Ok(())
                                    }
                                },
                            )
                    }));
                    let result = match attempt {
                        Ok(r) => r,
                        Err(payload) => {
                            status.fail(Failure::new(
                                "zoo_writer_panicked",
                                "actual encoder worker unwound",
                            ));
                            std::panic::resume_unwind(payload)
                        }
                    };
                    let published_ns = clock::now();
                    if let (Ok(ack), Some(hook)) = (&result, &observers.published) {
                        hook(ack);
                    }
                    let failed = result.is_err();
                    if let Err(e) = &result {
                        status.fail(e.clone());
                    }
                    if receipts
                        .send(Receipt {
                            token: job.token,
                            result,
                            published_ns,
                        })
                        .is_err()
                        || failed
                    {
                        break;
                    }
                }
            })
            .map_err(|e| Failure::new("zoo_writer_failed", e))?;
        Ok(Self {
            control,
            sender: Some(sender),
            receiver,
            handle: Some(handle),
            publication: Some(publication),
            inflight: false,
        })
    }
    pub fn submit(&mut self, token: Token, origin: Instant, pixels: Pixels) -> Result<(), Failure> {
        self.control.check(&token, &Deadline::at(origin))?;
        if self.inflight {
            return Err(Failure::new(
                "zoo_capture_correlation",
                "one writer job already outstanding",
            ));
        }
        self.sender
            .as_ref()
            .ok_or_else(|| Failure::new("zoo_cancelled", "writer closed"))?
            .try_send(Job {
                token,
                origin,
                pixels,
            })
            .map_err(|e| Failure::new("zoo_writer_failed", e))?;
        self.inflight = true;
        Ok(())
    }
    pub(crate) fn tmp_readonly(&self, readonly: bool) -> Result<(), Failure> {
        self.publication
            .as_ref()
            .expect("owned publication")
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tmp_readonly(readonly)
    }
    pub fn poll(&mut self) -> Result<Option<Receipt>, Failure> {
        match self.receiver.try_recv() {
            Ok(r) => {
                self.inflight = false;
                Ok(Some(r))
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(_) => Err(Failure::new(
                "zoo_writer_failed",
                "writer delivery channel closed",
            )),
        }
    }
    pub fn finish_run(mut self) -> Joined {
        // This absolute deadline is sent to the real parent BEFORE native join.
        // The parent encloses join/TLS/Appdrop/pipes in the same physical budget.
        self.control.begin_cleanup();
        self.sender.take();
        let join_error = self
            .handle
            .take()
            .expect("owned writer")
            .join()
            .err()
            .map(|_| Failure::new("zoo_writer_panicked", "encoder worker unwound"));
        if let Some(e) = &join_error {
            self.control.fail(e.clone());
        }
        let receipts = self.receiver.try_iter().collect();
        let shared = self.publication.take().expect("owned publication");
        let mut publication = Arc::try_unwrap(shared)
            .unwrap_or_else(|_| panic!("joined worker retained publication"))
            .into_inner()
            .unwrap_or_else(|p| p.into_inner());
        if let Err(e) = publication.cleanup_stage() {
            self.control.fail(e);
        }
        Joined {
            publication,
            receipts,
            join_error,
        }
    }
    pub fn finish(self) -> Result<(Publication, Vec<Receipt>), Failure> {
        let end = self.finish_run();
        if let Some(e) = end.join_error {
            Err(e)
        } else {
            Ok((end.publication, end.receipts))
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.control.stop();
            self.sender.take();
            let _ = handle.join();
        }
    }
}
