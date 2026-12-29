//! One explicit approval owns one JVM. The map, export jobs and hover UI
//! can retain their overlay settings without keeping that approval alive.
use super::{Data, Metric, Overlay, Scope};
use crate::{
    groovy::{Groovy, Hook, ScriptConfig, ScriptView},
    query::Progress,
    selection::{Mask, Region},
    tiles::Display,
    world::{Layers, World},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::Path,
    sync::{
        Arc, OnceLock, Weak,
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

#[cfg(test)]
#[path = "overlay_live_tests.rs"]
mod tests;

type Values = Box<[i64; 1024]>;

/// Owned exclusively by the window. Dropping it interrupts the current
/// callback, including when a tile or an export is still holding a reader.
pub struct MapSession(Arc<Client>);

struct Client {
    layers: Layers,
    source: String,
    display: ScriptView,
    stop: Arc<Progress>,
    requests: SyncSender<Request>,
    failure: Arc<OnceLock<String>>,
}

struct Request {
    region: Region,
    chunks: Option<Mask>,
    include_vacant: bool,
    wanted: Weak<()>,
    reply: Sender<Result<Values>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Reader(Weak<Client>);

impl PartialEq for Reader {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Drop for MapSession {
    fn drop(&mut self) {
        self.0.stop.cancel();
    }
}

impl MapSession {
    /// Call from a background job with a fresh progress handle. Retain no
    /// JAR path or launch configuration once the worker has started.
    pub fn open(
        jar: &Path,
        source: String,
        world: &World,
        display: impl Into<ScriptView>,
        stop: Arc<Progress>,
    ) -> Result<Self> {
        let check = || {
            ensure!(!stop.cancelled(), "Overlay scan cancelled");
            Ok(())
        };
        world.check_revision_while(check)?;
        let display = display.into();
        let worker = Groovy::start(
            jar,
            &source,
            Hook::live_overlay(ScriptConfig::View(display.clone())),
            &world.layers,
            &world.dimensions,
            Some(&stop.groovy),
        )?;
        world.check_revision_while(check)?;
        let layers = world.layers.clone();
        let (session, requests) = Self::channel(layers.clone(), source, display, stop.clone());
        let failure = session.0.failure.clone();
        thread::Builder::new()
            .name("Groovy map".into())
            .spawn(move || {
                // A cancelled viewport can abandon a request at any point.
                // Finish an in-flight region to keep the protocol aligned,
                // then skip any queued requests that nobody needs anymore.
                while let Ok(request) = requests.recv() {
                    if stop.cancelled() {
                        break;
                    }
                    if request.wanted.upgrade().is_none() {
                        continue;
                    }
                    let result = worker.scan(
                        &layers,
                        request.region,
                        Scope {
                            chunks: request.chunks.as_ref(),
                            progress: Some(&stop),
                            ..Default::default()
                        },
                        request.include_vacant,
                    );
                    if let Err(error) = &result {
                        if !stop.cancelled() {
                            let _ =
                                failure.set(format!("{}   ·   {error:#}", request.region.name()));
                        }
                        let _ = request.reply.send(result);
                        break;
                    }
                    let _ = request.reply.send(result);
                }
                // Worker teardown may wait for the launcher. Keep that wait
                // here, away from the foreground and the Rayon pool.
            })
            .context("Start Groovy map worker")?;
        Ok(session)
    }

    fn channel(
        layers: Layers,
        source: String,
        display: ScriptView,
        stop: Arc<Progress>,
    ) -> (Self, Receiver<Request>) {
        // Each renderer can have at most one outstanding read. A queued
        // request holds a mask, never a terrain tile or decoded NBT.
        let (requests, receiver) = mpsc::sync_channel(8);
        let client = Client {
            layers,
            source,
            display,
            stop,
            requests,
            failure: Arc::default(),
        };
        (Self(Arc::new(client)), receiver)
    }

    pub fn source(&self) -> &str {
        &self.0.source
    }

    pub fn display(&self) -> Display {
        self.0.display.terrain
    }

    pub fn script_view(&self) -> ScriptView {
        self.0.display.clone()
    }

    pub fn failure(&self) -> Option<&str> {
        self.0.failure.get().map(String::as_str)
    }

    pub fn stopped(&self) -> bool {
        self.0.stop.cancelled() || self.failure().is_some()
    }

    pub fn style(&self, mut style: Overlay) -> Result<Overlay> {
        ensure!(!self.stopped(), "Groovy map session ended");
        ensure!(style.metric == Metric::Script, "Expected a Script overlay");
        style.data = Some(Arc::new(Data::Map(Reader(Arc::downgrade(&self.0)))));
        Ok(style)
    }

    pub fn owns(&self, overlay: &Overlay) -> bool {
        matches!(overlay.data.as_deref(), Some(Data::Map(reader)) if reader.0.ptr_eq(&Arc::downgrade(&self.0)))
    }
}

impl Overlay {
    /// Reuse only the binding of an already active session. Code edited in
    /// the script field must go through a new approval to run in Java.
    pub fn restyle_map(&self, mut style: Self, source: &str) -> Option<Self> {
        let Data::Map(reader) = self.data.as_deref()? else {
            return None;
        };
        let client = reader.0.upgrade()?;
        if style.metric != Metric::Script
            || client.source != source
            || client.stop.cancelled()
            || client.failure.get().is_some()
        {
            return None;
        }
        style.data.clone_from(&self.data);
        Some(style)
    }
}

impl Reader {
    pub(crate) fn read(
        &self,
        layers: &Layers,
        region: Region,
        scope: Scope<'_>,
        include_vacant: bool,
    ) -> Result<Values> {
        scope.check()?;
        let client = self.0.upgrade().context("Groovy map session ended")?;
        ensure!(
            client.layers == *layers,
            "Groovy map belongs to a different dimension"
        );
        ensure!(!client.stop.cancelled(), "Groovy map session ended");
        let (reply, rx) = mpsc::channel();
        let wanted = Arc::new(());
        let mut request = Request {
            region,
            chunks: scope.chunks.copied(),
            include_vacant,
            wanted: Arc::downgrade(&wanted),
            reply,
        };
        loop {
            match client.requests.try_send(request) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return Err(client.error()),
                Err(TrySendError::Full(pending)) => {
                    scope.check()?;
                    ensure!(!client.stop.cancelled(), "Groovy map session ended");
                    request = pending;
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        loop {
            if let Err(err) = scope.check() {
                // An explicit Stop on a sum or export must also unblock
                // Java. Merely panning or zooming must not end the session.
                if !scope.preview {
                    client.stop.cancel();
                }
                return Err(err);
            }
            ensure!(!client.stop.cancelled(), "Groovy map session ended");
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(result) => {
                    scope.check()?;
                    ensure!(!client.stop.cancelled(), "Groovy map session ended");
                    return result;
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => bail!(client.error()),
            }
        }
    }
}

impl Client {
    fn error(&self) -> anyhow::Error {
        anyhow::anyhow!(
            "{}",
            self.failure
                .get()
                .map_or("Groovy map session ended", String::as_str)
        )
    }
}
