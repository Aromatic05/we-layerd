use std::{
    collections::BTreeMap,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result};
use we_renderer::{DmabufFrame, DmabufPlane, Frame, InputEvent, ShmFrame};

struct FollowerSlot {
    latest_frame: Option<Frame>,
    needs_reset: bool,
    reusable_mask: u32,
    wakeup_fd: OwnedFd,
}

#[derive(Default)]
struct SharedFrameInner {
    source: String,
    followers: BTreeMap<String, FollowerSlot>,
    forwarded_input: Vec<InputEvent>,
}

/// Zero-copy frame fan-out hub for Clone and Span multi-monitor modes.
/// A single primary worker runs the renderer session and duplicates frame fds
/// into each follower output's mailbox without copying pixel data.
#[derive(Clone, Default)]
pub(crate) struct SharedFrameHub {
    inner: Arc<Mutex<SharedFrameInner>>,
}

pub(crate) struct FollowerReceiver {
    output_name: String,
    hub: SharedFrameHub,
    wakeup_fd: OwnedFd,
}

impl SharedFrameHub {
    /// Buffer IDs are local to a renderer session, even when its source is unchanged.
    pub(crate) fn begin_session(&self, source: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        source.clone_into(&mut inner.source);
        for slot in inner.followers.values_mut() {
            slot.latest_frame = None;
            slot.needs_reset = true;
            slot.reusable_mask = 0;
        }
    }

    pub(crate) fn register_follower(
        &self,
        output_name: impl Into<String>,
    ) -> Result<FollowerReceiver> {
        let output_name = output_name.into();
        let raw_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err(std::io::Error::last_os_error())
                .context("failed to create follower frame wakeup eventfd");
        }
        let writer_fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let reader_fd =
            writer_fd.try_clone().context("failed to duplicate follower frame wakeup eventfd")?;
        let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.followers.insert(
            output_name.clone(),
            FollowerSlot {
                latest_frame: None,
                needs_reset: true,
                reusable_mask: 0,
                wakeup_fd: writer_fd,
            },
        );
        Ok(FollowerReceiver { output_name, hub: self.clone(), wakeup_fd: reader_fd })
    }

    /// Intersects the primary's reusable DMA-BUF mask with every active follower so
    /// the renderer never omits DMA-BUF fds for a buffer a follower has not imported yet.
    pub(crate) fn effective_reusable_mask(&self, primary_mask: u32) -> u32 {
        let inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.followers.values().fold(primary_mask, |mask, slot| mask & slot.reusable_mask)
    }

    pub(crate) fn publish(&self, frame: &Frame) {
        let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for slot in inner.followers.values_mut() {
            if let Ok(cloned) = clone_frame(frame) {
                slot.latest_frame = Some(cloned);
                let signal: u64 = 1;
                let _ = unsafe {
                    libc::write(
                        slot.wakeup_fd.as_raw_fd(),
                        (&signal as *const u64).cast::<libc::c_void>(),
                        std::mem::size_of::<u64>(),
                    )
                };
            }
        }
    }

    pub(crate) fn push_input(&self, events: impl IntoIterator<Item = InputEvent>) {
        let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.forwarded_input.extend(events);
    }

    pub(crate) fn drain_input(&self) -> Vec<InputEvent> {
        let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut inner.forwarded_input)
    }
}

impl FollowerReceiver {
    pub(crate) fn wakeup_raw_fd(&self) -> i32 {
        self.wakeup_fd.as_raw_fd()
    }

    pub(crate) fn set_reusable_mask(&self, mask: u32) {
        let mut inner = self.hub.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = inner.followers.get_mut(&self.output_name) {
            // Until the first new frame is taken, the follower still owns the old cache.
            if !slot.needs_reset {
                slot.reusable_mask = mask;
            }
        }
    }

    pub(crate) fn take_latest_frame(&self) -> Option<(Frame, Option<String>)> {
        let mut drained: u64 = 0;
        let _ = unsafe {
            libc::read(
                self.wakeup_fd.as_raw_fd(),
                (&mut drained as *mut u64).cast::<libc::c_void>(),
                std::mem::size_of::<u64>(),
            )
        };
        let mut inner = self.hub.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let slot = inner.followers.get_mut(&self.output_name)?;
        let frame = slot.latest_frame.take()?;
        let new_source = std::mem::take(&mut slot.needs_reset).then(|| inner.source.clone());
        Some((frame, new_source))
    }

    pub(crate) fn push_input(&self, events: impl IntoIterator<Item = InputEvent>) {
        self.hub.push_input(events);
    }
}

impl Drop for FollowerReceiver {
    fn drop(&mut self) {
        let mut inner = self.hub.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.followers.remove(&self.output_name);
    }
}

pub(crate) fn clone_frame(frame: &Frame) -> Result<Frame> {
    match frame {
        Frame::Dmabuf(dmabuf) => {
            let mut planes = Vec::with_capacity(dmabuf.planes.len());
            for plane in &dmabuf.planes {
                planes.push(DmabufPlane {
                    fd: plane.fd.try_clone().context("failed to dup DMA-BUF plane fd")?,
                    offset: plane.offset,
                    stride: plane.stride,
                });
            }
            Ok(Frame::Dmabuf(DmabufFrame {
                width: dmabuf.width,
                height: dmabuf.height,
                drm_fourcc: dmabuf.drm_fourcc,
                drm_modifier: dmabuf.drm_modifier,
                flags: dmabuf.flags,
                serial: dmabuf.serial,
                pts_ns: dmabuf.pts_ns,
                buffer_id: dmabuf.buffer_id,
                fds_omitted: dmabuf.fds_omitted,
                planes,
            }))
        }
        Frame::Shm(shm) => Ok(Frame::Shm(ShmFrame {
            width: shm.width,
            height: shm.height,
            stride: shm.stride,
            size: shm.size,
            serial: shm.serial,
            pts_ns: shm.pts_ns,
            fd: shm.fd.try_clone().context("failed to dup SHM frame fd")?,
        })),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use we_renderer::{Frame, ShmFrame};

    use super::SharedFrameHub;

    fn test_shm_frame(serial: u64) -> Frame {
        let (a, _b) = UnixStream::pair().expect("socket pair");
        Frame::Shm(ShmFrame {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            size: 1920 * 1080 * 4,
            serial,
            pts_ns: serial * 16_000_000,
            fd: a.into(),
        })
    }

    #[test]
    fn shared_frame_hub_intersects_reusable_masks_and_delivers_latest_frame() {
        let hub = SharedFrameHub::default();
        hub.begin_session("first");
        assert_eq!(hub.effective_reusable_mask(0b111), 0b111);

        let follower_a = hub.register_follower("HDMI-1").expect("register follower A");
        let follower_b = hub.register_follower("DP-2").expect("register follower B");
        assert_eq!(hub.effective_reusable_mask(0b111), 0);

        hub.publish(&test_shm_frame(1));
        hub.publish(&test_shm_frame(2));
        let (delivered, source) = follower_a.take_latest_frame().expect("latest frame");
        assert_eq!(source.as_deref(), Some("first"));
        match delivered {
            Frame::Shm(shm) => assert_eq!(shm.serial, 2),
            Frame::Dmabuf(_) => panic!("expected SHM frame"),
        }
        assert!(follower_a.take_latest_frame().is_none());
        follower_b.take_latest_frame().expect("latest frame");
        follower_a.set_reusable_mask(0b101);
        follower_b.set_reusable_mask(0b110);
        assert_eq!(hub.effective_reusable_mask(0b111), 0b100);

        drop(follower_b);
        assert_eq!(hub.effective_reusable_mask(0b111), 0b101);
    }
}
