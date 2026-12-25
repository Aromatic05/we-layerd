use std::{
    fs, io,
    mem::{size_of, zeroed},
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    path::{Path, PathBuf},
};

use anyhow::{anyhow, bail, Context, Result};
use we_core::install_layout::expand_tilde;

pub(crate) const PROTOCOL_MAGIC: u32 = 0x5745_504C; // 'WEPL'
pub(crate) const PROTOCOL_VERSION: u32 = 1;
pub(crate) const MAX_PLANES: usize = 4;
pub(crate) const MAX_OUTPUT_NAME: usize = 64;
pub(crate) const MAX_DMABUF_FORMATS: usize = 128;
pub(crate) const INVALID_BUFFER_ID: u32 = u32::MAX;

pub(crate) const PLASMA_PLUGIN_ID: &str = "io.github.weLayerd.plasma";
pub(crate) const PLASMA_SOCKET_ENV: &str = "WE_LAYERD_PLASMA_SOCKET";

pub(crate) const MSG_HELLO: u32 = 1;
pub(crate) const MSG_RESIZE: u32 = 2;
pub(crate) const MSG_FRAME_ACK: u32 = 3;
pub(crate) const MSG_POINTER_EVENT: u32 = 4;
pub(crate) const MSG_DMABUF_FORMATS: u32 = 5;

pub(crate) const MSG_WELCOME: u32 = 100;
pub(crate) const MSG_FRAME_DMABUF: u32 = 101;
pub(crate) const MSG_FRAME_SHM: u32 = 102;
pub(crate) const MSG_CLEAR: u32 = 103;

pub(crate) const POINTER_MOVE: u32 = 1;
pub(crate) const POINTER_DOWN: u32 = 2;
pub(crate) const POINTER_UP: u32 = 3;
pub(crate) const POINTER_WHEEL: u32 = 4;
pub(crate) const POINTER_FOCUS: u32 = 5;

pub(crate) const SHM_FORMAT_XRGB8888: u32 = 0;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireHeader {
    pub(crate) magic: u32,
    pub(crate) version: u32,
    pub(crate) kind: u32,
    pub(crate) payload_size: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct WireHello {
    pub(crate) header: WireHeader,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_milli: u32,
    pub(crate) graphics_api: u32,
    pub(crate) supports_dmabuf: u8,
    pub(crate) supports_modifiers: u8,
    pub(crate) supports_external_oes: u8,
    pub(crate) _pad: u8,
    pub(crate) output_name: [u8; MAX_OUTPUT_NAME],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireResize {
    pub(crate) header: WireHeader,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_milli: u32,
    pub(crate) _pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireFrameAck {
    pub(crate) header: WireHeader,
    pub(crate) serial: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WirePointerEvent {
    pub(crate) header: WireHeader,
    pub(crate) event_type: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) button_or_dx: i32,
    pub(crate) extra_or_dy: i32,
    pub(crate) _pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireDmabufFormatEntry {
    pub(crate) fourcc: u32,
    pub(crate) _pad: u32,
    pub(crate) modifier: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireWelcome {
    pub(crate) header: WireHeader,
    pub(crate) interactive: u8,
    pub(crate) prefer_dmabuf: u8,
    pub(crate) allow_shm_fallback: u8,
    pub(crate) _pad: u8,
    pub(crate) fps: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireFrameDmabuf {
    pub(crate) header: WireHeader,
    pub(crate) serial: u64,
    pub(crate) pts_ns: u64,
    pub(crate) drm_modifier: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) drm_fourcc: u32,
    pub(crate) flags: u32,
    pub(crate) buffer_id: u32,
    pub(crate) num_planes: u32,
    pub(crate) fds_omitted: u8,
    pub(crate) y_inverted: u8,
    pub(crate) _pad: [u8; 2],
    pub(crate) plane_offsets: [u32; MAX_PLANES],
    pub(crate) plane_strides: [u32; MAX_PLANES],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireFrameShm {
    pub(crate) header: WireHeader,
    pub(crate) serial: u64,
    pub(crate) pts_ns: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
    pub(crate) size: u32,
    pub(crate) format: u32,
    pub(crate) _pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WireClear {
    pub(crate) header: WireHeader,
    pub(crate) reason: u32,
    pub(crate) _pad: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HelloInfo {
    pub(crate) output_name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_milli: u32,
    pub(crate) graphics_api: u32,
    pub(crate) supports_dmabuf: bool,
    pub(crate) supports_modifiers: bool,
    pub(crate) supports_external_oes: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ClientMessage {
    Hello(HelloInfo),
    Resize { width: u32, height: u32, scale_milli: u32 },
    FrameAck { serial: u64 },
    PointerEvent { event_type: u32, x: f32, y: f32, button_or_dx: i32, extra_or_dy: i32 },
    DmabufFormats(Vec<(u32, u64)>),
}

pub(crate) fn resolve_socket_path(configured: &str) -> PathBuf {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return expand_tilde(trimmed);
    }
    if let Ok(env_path) = std::env::var(PLASMA_SOCKET_ENV) {
        if !env_path.trim().is_empty() {
            return expand_tilde(env_path.trim());
        }
    }
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !runtime_dir.trim().is_empty() {
            return PathBuf::from(runtime_dir).join("we-layerd-plasma.sock");
        }
    }
    PathBuf::from("/tmp/we-layerd-plasma.sock")
}

pub(crate) fn plasma_plugin_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(data_home) = std::env::var("XDG_DATA_HOME") {
        if !data_home.trim().is_empty() {
            dirs.push(PathBuf::from(data_home).join("plasma/wallpapers").join(PLASMA_PLUGIN_ID));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            let local_share = PathBuf::from(home)
                .join(".local/share/plasma/wallpapers")
                .join(PLASMA_PLUGIN_ID);
            if !dirs.contains(&local_share) {
                dirs.push(local_share);
            }
        }
    }
    dirs.push(PathBuf::from("/usr/local/share/plasma/wallpapers").join(PLASMA_PLUGIN_ID));
    dirs.push(PathBuf::from("/usr/share/plasma/wallpapers").join(PLASMA_PLUGIN_ID));
    dirs
}

pub(crate) fn installed_plasma_plugin_dir() -> Option<PathBuf> {
    plasma_plugin_search_dirs().into_iter().find(|dir| {
        dir.join("metadata.json").is_file()
            && dir.join("contents/ui/plugin/libwe_plasma_plugin.so").is_file()
    })
}

pub(crate) fn plasma_plugin_active_in_desktop_config() -> bool {
    let config_path = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .map(|dir| dir.join("plasma-org.kde.plasma.desktop-appletsrc"));

    let Some(path) = config_path else {
        return false;
    };
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    contents.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == format!("wallpaperplugin={PLASMA_PLUGIN_ID}")
    })
}

pub(crate) fn should_auto_select_plasma() -> bool {
    installed_plasma_plugin_dir().is_some() && plasma_plugin_active_in_desktop_config()
}

pub(crate) fn decode_client_message(bytes: &[u8]) -> Result<ClientMessage> {
    if bytes.len() < size_of::<WireHeader>() {
        bail!("Plasma bridge packet too small ({} bytes)", bytes.len());
    }
    let header: WireHeader = read_pod(bytes)?;
    if header.magic != PROTOCOL_MAGIC || header.version != PROTOCOL_VERSION {
        bail!(
            "unexpected Plasma bridge header magic=0x{:08x} version={}",
            header.magic,
            header.version
        );
    }

    match header.kind {
        MSG_HELLO => {
            let msg: WireHello = read_pod(bytes)?;
            let nul_pos = msg
                .output_name
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(msg.output_name.len());
            let output_name =
                String::from_utf8_lossy(&msg.output_name[..nul_pos]).trim().to_string();
            Ok(ClientMessage::Hello(HelloInfo {
                output_name,
                width: msg.width,
                height: msg.height,
                scale_milli: msg.scale_milli,
                graphics_api: msg.graphics_api,
                supports_dmabuf: msg.supports_dmabuf != 0,
                supports_modifiers: msg.supports_modifiers != 0,
                supports_external_oes: msg.supports_external_oes != 0,
            }))
        }
        MSG_RESIZE => {
            let msg: WireResize = read_pod(bytes)?;
            Ok(ClientMessage::Resize {
                width: msg.width,
                height: msg.height,
                scale_milli: msg.scale_milli,
            })
        }
        MSG_FRAME_ACK => {
            let msg: WireFrameAck = read_pod(bytes)?;
            Ok(ClientMessage::FrameAck { serial: msg.serial })
        }
        MSG_POINTER_EVENT => {
            let msg: WirePointerEvent = read_pod(bytes)?;
            Ok(ClientMessage::PointerEvent {
                event_type: msg.event_type,
                x: msg.x,
                y: msg.y,
                button_or_dx: msg.button_or_dx,
                extra_or_dy: msg.extra_or_dy,
            })
        }
        MSG_DMABUF_FORMATS => {
            let prefix_len = size_of::<WireHeader>() + 8;
            if bytes.len() < prefix_len {
                bail!("truncated Plasma DmabufFormats packet");
            }
            let count = u32::from_ne_bytes(bytes[16..20].try_into().unwrap()) as usize;
            let capped = count.min(MAX_DMABUF_FORMATS);
            let entry_size = size_of::<WireDmabufFormatEntry>();
            let required = prefix_len + capped * entry_size;
            if bytes.len() < required {
                bail!("Plasma DmabufFormats count={count} exceeds packet length {}", bytes.len());
            }
            let mut formats = Vec::with_capacity(capped);
            for index in 0..capped {
                let offset = prefix_len + index * entry_size;
                let entry: WireDmabufFormatEntry = read_pod(&bytes[offset..])?;
                formats.push((entry.fourcc, entry.modifier));
            }
            Ok(ClientMessage::DmabufFormats(formats))
        }
        other => bail!("unknown Plasma bridge client message kind {other}"),
    }
}

pub(crate) fn encode_welcome(
    interactive: bool,
    prefer_dmabuf: bool,
    allow_shm_fallback: bool,
    fps: u32,
) -> WireWelcome {
    WireWelcome {
        header: WireHeader {
            magic: PROTOCOL_MAGIC,
            version: PROTOCOL_VERSION,
            kind: MSG_WELCOME,
            payload_size: (size_of::<WireWelcome>() - size_of::<WireHeader>()) as u32,
        },
        interactive: u8::from(interactive),
        prefer_dmabuf: u8::from(prefer_dmabuf),
        allow_shm_fallback: u8::from(allow_shm_fallback),
        _pad: 0,
        fps,
    }
}

pub(crate) fn encode_clear(reason: u32) -> WireClear {
    WireClear {
        header: WireHeader {
            magic: PROTOCOL_MAGIC,
            version: PROTOCOL_VERSION,
            kind: MSG_CLEAR,
            payload_size: (size_of::<WireClear>() - size_of::<WireHeader>()) as u32,
        },
        reason,
        _pad: 0,
    }
}

pub(crate) fn as_bytes<T: Copy>(value: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((value as *const T).cast::<u8>(), size_of::<T>()) }
}

fn read_pod<T: Copy>(bytes: &[u8]) -> Result<T> {
    if bytes.len() < size_of::<T>() {
        bail!("packet too short: got {} bytes, need {}", bytes.len(), size_of::<T>());
    }
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.as_mut_ptr().cast::<u8>(), size_of::<T>());
        Ok(out.assume_init())
    }
}

pub(crate) struct SeqPacketListener {
    fd: OwnedFd,
    path: PathBuf,
}

impl SeqPacketListener {
    pub(crate) fn bind(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create Plasma socket parent dir {}", parent.display())
                })?;
            }
        }
        let _ = fs::remove_file(path);

        let raw_fd = unsafe {
            libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0)
        };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error()).context("failed to create Plasma bridge socket");
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

        let mut addr: libc::sockaddr_un = unsafe { zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let path_bytes = path.as_os_str().as_encoded_bytes();
        if path_bytes.is_empty() || path_bytes.len() >= addr.sun_path.len() {
            return Err(anyhow!("Plasma bridge socket path is invalid or too long: {}", path.display()));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(
                path_bytes.as_ptr().cast::<libc::c_char>(),
                addr.sun_path.as_mut_ptr(),
                path_bytes.len(),
            );
        }

        let bind_rc = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&addr as *const libc::sockaddr_un).cast::<libc::sockaddr>(),
                size_of::<libc::sockaddr_un>() as libc::socklen_t,
            )
        };
        if bind_rc != 0 {
            return Err(io::Error::last_os_error())
                .with_context(|| format!("failed to bind Plasma socket {}", path.display()));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }

        let listen_rc = unsafe { libc::listen(fd.as_raw_fd(), 16) };
        if listen_rc != 0 {
            return Err(io::Error::last_os_error()).context("failed to listen on Plasma socket");
        }

        Ok(Self { fd, path: path.to_path_buf() })
    }

    pub(crate) fn accept(&self) -> Result<Option<SeqPacketStream>> {
        let client_fd = unsafe {
            libc::accept4(
                self.fd.as_raw_fd(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            )
        };
        if client_fd < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock || err.kind() == io::ErrorKind::Interrupted {
                return Ok(None);
            }
            return Err(err).context("failed to accept Plasma bridge connection");
        }
        Ok(Some(SeqPacketStream { fd: unsafe { OwnedFd::from_raw_fd(client_fd) } }))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SeqPacketListener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) struct SeqPacketStream {
    fd: OwnedFd,
}

impl SeqPacketStream {
    pub(crate) fn as_raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    pub(crate) fn send_packet(&self, payload: &[u8], fds: &[RawFd]) -> io::Result<()> {
        if fds.len() > MAX_PLANES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "too many file descriptors for Plasma packet",
            ));
        }
        let mut iov = libc::iovec {
            iov_base: payload.as_ptr() as *mut libc::c_void,
            iov_len: payload.len(),
        };

        let mut msg: libc::msghdr = unsafe { zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;

        let mut cmsg_buf = vec![0u8; unsafe { libc::CMSG_SPACE((size_of::<RawFd>() * MAX_PLANES) as u32) } as usize];
        if !fds.is_empty() {
            let fd_bytes = size_of_val(fds);
            msg.msg_control = cmsg_buf.as_mut_ptr().cast::<libc::c_void>();
            msg.msg_controllen = unsafe { libc::CMSG_SPACE(fd_bytes as u32) } as _;
            unsafe {
                let cmsg = libc::CMSG_FIRSTHDR(&msg);
                (*cmsg).cmsg_level = libc::SOL_SOCKET;
                (*cmsg).cmsg_type = libc::SCM_RIGHTS;
                (*cmsg).cmsg_len = libc::CMSG_LEN(fd_bytes as u32) as _;
                std::ptr::copy_nonoverlapping(
                    fds.as_ptr().cast::<u8>(),
                    libc::CMSG_DATA(cmsg),
                    fd_bytes,
                );
            }
        }

        let sent = unsafe { libc::sendmsg(self.fd.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        if sent as usize != payload.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "short Plasma packet send"));
        }
        Ok(())
    }

    pub(crate) fn recv_packet(&self) -> io::Result<Option<(Vec<u8>, Vec<OwnedFd>)>> {
        let mut buf = vec![0u8; 4096];
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast::<libc::c_void>(),
            iov_len: buf.len(),
        };
        let mut cmsg_buf =
            vec![0u8; unsafe { libc::CMSG_SPACE((size_of::<RawFd>() * MAX_PLANES) as u32) } as usize];
        let mut msg: libc::msghdr = unsafe { zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cmsg_buf.as_mut_ptr().cast::<libc::c_void>();
        msg.msg_controllen = cmsg_buf.len() as _;

        let n = unsafe {
            libc::recvmsg(
                self.fd.as_raw_fd(),
                &mut msg,
                libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock || err.kind() == io::ErrorKind::Interrupted {
                return Ok(None);
            }
            return Err(err);
        }
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Plasma bridge peer closed connection",
            ));
        }
        buf.truncate(n as usize);

        let mut fds = Vec::new();
        unsafe {
            let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let data_len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    let fd_count = data_len / size_of::<RawFd>();
                    let data_ptr = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                    for i in 0..fd_count {
                        let raw = std::ptr::read_unaligned(data_ptr.add(i));
                        if raw >= 0 {
                            fds.push(OwnedFd::from_raw_fd(raw));
                        }
                    }
                }
                cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
            }
        }
        Ok(Some((buf, fds)))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    fn seqpacket_pair() -> (SeqPacketStream, SeqPacketStream) {
        let mut fds = [-1i32; 2];
        let rc = unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
                fds.as_mut_ptr(),
            )
        };
        assert_eq!(rc, 0);
        unsafe {
            (
                SeqPacketStream { fd: OwnedFd::from_raw_fd(fds[0]) },
                SeqPacketStream { fd: OwnedFd::from_raw_fd(fds[1]) },
            )
        }
    }

    #[test]
    fn wire_protocol_round_trips_hello_and_shm_fd() {
        let (client, server) = seqpacket_pair();

        let mut output_name = [0u8; MAX_OUTPUT_NAME];
        output_name[..4].copy_from_slice(b"DP-1");
        let hello = WireHello {
            header: WireHeader {
                magic: PROTOCOL_MAGIC,
                version: PROTOCOL_VERSION,
                kind: MSG_HELLO,
                payload_size: (size_of::<WireHello>() - size_of::<WireHeader>()) as u32,
            },
            width: 2560,
            height: 1440,
            scale_milli: 1500,
            graphics_api: 1,
            supports_dmabuf: 1,
            supports_modifiers: 1,
            supports_external_oes: 1,
            _pad: 0,
            output_name,
        };
        client.send_packet(as_bytes(&hello), &[]).unwrap();

        let (raw, fds) = server.recv_packet().unwrap().expect("hello packet");
        assert!(fds.is_empty());
        let decoded = decode_client_message(&raw).unwrap();
        assert_eq!(
            decoded,
            ClientMessage::Hello(HelloInfo {
                output_name: "DP-1".to_string(),
                width: 2560,
                height: 1440,
                scale_milli: 1500,
                graphics_api: 1,
                supports_dmabuf: true,
                supports_modifiers: true,
                supports_external_oes: true,
            })
        );

        let name = std::ffi::CString::new("we-plasma-test").unwrap();
        let memfd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        assert!(memfd >= 0);
        let payload = b"PIXELDATA";
        unsafe {
            assert_eq!(
                libc::write(memfd, payload.as_ptr().cast(), payload.len()),
                payload.len() as isize
            );
            libc::lseek(memfd, 0, libc::SEEK_SET);
        }
        let owned = unsafe { OwnedFd::from_raw_fd(memfd) };

        let shm = WireFrameShm {
            header: WireHeader {
                magic: PROTOCOL_MAGIC,
                version: PROTOCOL_VERSION,
                kind: MSG_FRAME_SHM,
                payload_size: (size_of::<WireFrameShm>() - size_of::<WireHeader>()) as u32,
            },
            serial: 7,
            pts_ns: 999,
            width: 64,
            height: 64,
            stride: 256,
            size: 16384,
            format: SHM_FORMAT_XRGB8888,
            _pad: 0,
        };
        server.send_packet(as_bytes(&shm), &[owned.as_raw_fd()]).unwrap();
        drop(owned);

        let (rx_bytes, rx_fds) = client.recv_packet().unwrap().expect("shm packet");
        assert_eq!(rx_bytes.len(), size_of::<WireFrameShm>());
        assert_eq!(rx_fds.len(), 1);
        let mut file = fs::File::from(rx_fds.into_iter().next().unwrap());
        let mut content = Vec::new();
        file.read_to_end(&mut content).unwrap();
        assert_eq!(content, payload);
    }

    #[test]
    fn wire_protocol_decodes_dmabuf_formats_and_pointer_events() {
        let mut packet = Vec::new();
        let hdr = WireHeader {
            magic: PROTOCOL_MAGIC,
            version: PROTOCOL_VERSION,
            kind: MSG_DMABUF_FORMATS,
            payload_size: (8 + 2 * size_of::<WireDmabufFormatEntry>()) as u32,
        };
        packet.extend_from_slice(as_bytes(&hdr));
        packet.extend_from_slice(&2u32.to_ne_bytes());
        packet.extend_from_slice(&0u32.to_ne_bytes());
        let e1 = WireDmabufFormatEntry { fourcc: 0x3432_5258, _pad: 0, modifier: 0 };
        let e2 = WireDmabufFormatEntry { fourcc: 0x3432_5241, _pad: 0, modifier: 0x0100_0000_0000_0010 };
        packet.extend_from_slice(as_bytes(&e1));
        packet.extend_from_slice(as_bytes(&e2));

        let decoded = decode_client_message(&packet).unwrap();
        assert_eq!(
            decoded,
            ClientMessage::DmabufFormats(vec![
                (0x3432_5258, 0),
                (0x3432_5241, 0x0100_0000_0000_0010),
            ])
        );
    }
}
