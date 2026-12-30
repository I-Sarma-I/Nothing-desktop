use crate::protocol::{
    EqualizerProfile, Frame, FrameParser, anc, encode_frame,
};
use crate::storage::PairedDevice;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::Bluetooth::{AF_BTH, BTHPROTO_RFCOMM, SOCKADDR_BTH};
use windows_sys::core::GUID;
use windows_sys::Win32::Networking::WinSock::{
    FD_SET, FIONBIO, INVALID_SOCKET, SD_BOTH, SOCK_STREAM, SO_ERROR, SOL_SOCKET, SOCKET,
    TIMEVAL, WSAEALREADY, WSAEINPROGRESS, WSAEWOULDBLOCK, WSADATA, WSAGetLastError,
    WSAStartup, closesocket, connect, getsockopt, ioctlsocket, recv, select, send, shutdown,
    socket,
};

const SERVICE_ID: GUID = GUID {
    data1: 0xAEAC_4A03,
    data2: 0xDFF5,
    data3: 0x498F,
    data4: [0x84, 0x3A, 0x34, 0x48, 0x7C, 0xF1, 0x33, 0xEB],
};
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const OPERATION_REUSE: Duration = Duration::from_secs(30);

enum ReaderMessage {
    Frame(Frame),
    Lost(String),
}

pub struct HeadphoneClient {
    socket: SOCKET,
    receiver: Receiver<ReaderMessage>,
    reader_stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    last_operation: [Instant; 256],
    next_operation: u8,
    received: Arc<AtomicU64>,
    transmitted: u64,
    connected: bool,
}

impl HeadphoneClient {
    pub fn connect(device: &PairedDevice) -> io::Result<Self> {
        initialize_winsock()?;
        let socket = unsafe { socket(i32::from(AF_BTH), SOCK_STREAM, BTHPROTO_RFCOMM as i32) };
        if socket == INVALID_SOCKET {
            return Err(last_socket_error("Create RFCOMM socket"));
        }
        let mut nonblocking = 1u32;
        if unsafe { ioctlsocket(socket, FIONBIO, &mut nonblocking) } != 0 {
            let error = last_socket_error("Set nonblocking mode");
            unsafe { closesocket(socket) };
            return Err(error);
        }

        let endpoint = SOCKADDR_BTH {
            addressFamily: AF_BTH,
            btAddr: device.address,
            serviceClassId: SERVICE_ID,
            port: 0,
        };
        let result = unsafe {
            connect(
                socket,
                (&endpoint as *const SOCKADDR_BTH).cast(),
                size_of::<SOCKADDR_BTH>() as i32,
            )
        };
        if result != 0 {
            let error = unsafe { WSAGetLastError() };
            if !matches!(error, WSAEWOULDBLOCK | WSAEINPROGRESS | WSAEALREADY) {
                unsafe { closesocket(socket) };
                return Err(socket_error("Connect to NT LINK", error));
            }
            if let Err(failure) = wait_for_connect(socket, Duration::from_secs(15)) {
                unsafe { closesocket(socket) };
                return Err(failure);
            }
        }

        let (sender, receiver) = mpsc::channel();
        let reader_stop = Arc::new(AtomicBool::new(false));
        let received = Arc::new(AtomicU64::new(0));
        let stop = Arc::clone(&reader_stop);
        let counter = Arc::clone(&received);
        let reader = thread::Builder::new()
            .name("nothing-rfcomm-reader".into())
            .spawn(move || receive_loop(socket, sender, stop, counter))?;
        Ok(Self {
            socket,
            receiver,
            reader_stop,
            reader: Some(reader),
            last_operation: [Instant::now() - OPERATION_REUSE; 256],
            next_operation: 0,
            received,
            transmitted: 0,
            connected: true,
        })
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    pub fn transmitted(&self) -> u64 {
        self.transmitted
    }

    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    pub fn request<F>(&mut self, command: u16, payload: &[u8], mut notification: F) -> io::Result<Vec<u8>>
    where
        F: FnMut(Frame),
    {
        if !self.connected {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Connect your headphone first."));
        }
        let id = self.reserve_operation()?;
        let frame = encode_frame(command, id, payload)
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        self.send_all(&frame, deadline)?;
        self.transmitted += 1;

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("No reply to 0x{command:04X}. Device may be busy or this firmware may not support it."),
                ));
            }
            match self.receiver.recv_timeout(remaining.min(Duration::from_millis(50))) {
                Ok(ReaderMessage::Frame(frame)) if frame.operation == 0 => notification(frame),
                Ok(ReaderMessage::Frame(frame))
                    if frame.operation == id && frame.command == (command & 0x7FFF) =>
                {
                    return Ok(frame.payload);
                }
                Ok(ReaderMessage::Frame(_)) => {}
                Ok(ReaderMessage::Lost(message)) => {
                    self.connected = false;
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, message));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.connected = false;
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "Bluetooth reader stopped."));
                }
            }
        }
    }

    pub fn drain_notifications<F>(&mut self, mut notification: F) -> io::Result<()>
    where
        F: FnMut(Frame),
    {
        loop {
            match self.receiver.try_recv() {
                Ok(ReaderMessage::Frame(frame)) if frame.operation == 0 => notification(frame),
                Ok(ReaderMessage::Frame(_)) => {}
                Ok(ReaderMessage::Lost(message)) => {
                    self.connected = false;
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, message));
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.connected = false;
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "Bluetooth reader stopped."));
                }
            }
        }
    }

    fn reserve_operation(&mut self) -> io::Result<u8> {
        for _ in 0..255 {
            self.next_operation = (self.next_operation % 255) + 1;
            if self.last_operation[usize::from(self.next_operation)].elapsed() > OPERATION_REUSE {
                self.last_operation[usize::from(self.next_operation)] = Instant::now();
                return Ok(self.next_operation);
            }
        }
        Err(io::Error::other("Too many commands. Wait a moment and retry."))
    }

    fn send_all(&self, bytes: &[u8], deadline: Instant) -> io::Result<()> {
        let mut offset = 0;
        while offset < bytes.len() {
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "Bluetooth send timed out."));
            }
            let result = unsafe {
                send(
                    self.socket,
                    bytes[offset..].as_ptr().cast(),
                    (bytes.len() - offset) as i32,
                    0,
                )
            };
            if result > 0 {
                offset += result as usize;
            } else if result == 0 {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "Bluetooth connection closed."));
            } else {
                let error = unsafe { WSAGetLastError() };
                if error != WSAEWOULDBLOCK {
                    return Err(socket_error("Send", error));
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        Ok(())
    }

    pub fn write<F>(&mut self, command: u16, payload: &[u8], notification: F) -> io::Result<()>
    where
        F: FnMut(Frame),
    {
        let ack = self.request(command, payload, notification)?;
        if ack.first().is_some_and(|status| *status != 0) {
            return Err(io::Error::other(format!("Device rejected 0x{command:04X} (status {}).", ack[0])));
        }
        Ok(())
    }

    pub fn read_byte<F>(&mut self, command: u16, notification: F) -> io::Result<u8>
    where
        F: FnMut(Frame),
    {
        let data = self.request(command, &[], notification)?;
        if data.len() != 1 {
            return Err(io::Error::other(format!("Unexpected response to 0x{command:04X}.")));
        }
        Ok(data[0])
    }

    pub fn read_firmware<F>(&mut self, notification: F) -> io::Result<String>
    where
        F: FnMut(Frame),
    {
        let data = self.request(0xC042, &[], notification)?;
        Ok(String::from_utf8_lossy(&data)
            .trim_matches(|character: char| character == '\0' || character == ' ' || character == '\r' || character == '\n')
            .to_owned())
    }

    pub fn set_anc<F>(&mut self, mode: u8, mut notification: F) -> io::Result<()>
    where
        F: FnMut(Frame),
    {
        if !matches!(mode, 1 | 2 | 3 | 4 | 5 | 7) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Unsupported ANC mode."));
        }
        self.write(0xF00F, &[1, mode, 0], &mut notification)?;
        if anc(&self.request(0xC01E, &[], &mut notification)?) != Ok(mode) {
            return Err(io::Error::other("Noise control read-back did not match."));
        }
        Ok(())
    }

    pub fn set_byte<F>(&mut self, write: u16, read: u16, value: u8, mut notification: F) -> io::Result<()>
    where
        F: FnMut(Frame),
    {
        self.write(write, &[value], &mut notification)?;
        if self.read_byte(read, &mut notification)? != value {
            return Err(io::Error::other("Setting was not confirmed by the headphone."));
        }
        Ok(())
    }

    pub fn set_balanced<F>(&mut self, mut notification: F) -> io::Result<()>
    where
        F: FnMut(Frame),
    {
        self.write(0xF010, &[0, 0], &mut notification)?;
        if self.read_byte(0xC01F, &mut notification)? != 0 {
            return Err(io::Error::other("Balanced preset was not confirmed."));
        }
        Ok(())
    }

    pub fn set_equalizer<F>(&mut self, profile: &EqualizerProfile, mut notification: F) -> io::Result<()>
    where
        F: FnMut(Frame),
    {
        let bytes = profile
            .encode()
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        self.write(0xF050, &bytes, &mut notification)?;
        let read = EqualizerProfile::decode(&self.request(0xC04D, &[0], &mut notification)?)
            .map_err(io::Error::other)?;
        if !read.equivalent_to(profile) {
            return Err(io::Error::other("Custom curve read-back did not match. The active preset was not changed."));
        }
        self.write(0xF010, &[5, 0], &mut notification)?;
        if self.read_byte(0xC01F, &mut notification)? != 5 {
            return Err(io::Error::other("Custom curve saved, but active preset was not confirmed."));
        }
        Ok(())
    }
}

impl Drop for HeadphoneClient {
    fn drop(&mut self) {
        self.connected = false;
        self.reader_stop.store(true, Ordering::Relaxed);
        unsafe {
            shutdown(self.socket, SD_BOTH);
            closesocket(self.socket);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn initialize_winsock() -> io::Result<()> {
    static RESULT: OnceLock<Result<(), i32>> = OnceLock::new();
    match RESULT.get_or_init(|| {
        let mut data = MaybeUninit::<WSADATA>::zeroed();
        let error = unsafe { WSAStartup(0x0202, data.as_mut_ptr()) };
        if error == 0 { Ok(()) } else { Err(error) }
    }) {
        Ok(()) => Ok(()),
        Err(error) => Err(socket_error("Initialize Windows sockets", *error)),
    }
}

fn wait_for_connect(socket: SOCKET, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Timed out connecting to the headphone's NT LINK service."));
        }
        let mut writable = FD_SET::default();
        writable.fd_count = 1;
        writable.fd_array[0] = socket;
        let mut errors = FD_SET::default();
        errors.fd_count = 1;
        errors.fd_array[0] = socket;
        let mut poll = TIMEVAL {
            tv_sec: 0,
            tv_usec: 100_000,
        };
        let result = unsafe { select(0, ptr::null_mut(), &mut writable, &mut errors, &mut poll) };
        if result < 0 {
            return Err(last_socket_error("Poll connection"));
        }
        if result == 0 {
            continue;
        }
        let mut error = 0i32;
        let mut size = size_of::<i32>() as i32;
        if unsafe {
            getsockopt(
                socket,
                SOL_SOCKET,
                SO_ERROR,
                (&mut error as *mut i32).cast(),
                &mut size,
            )
        } != 0
        {
            return Err(last_socket_error("Read socket status"));
        }
        if error != 0 {
            return Err(socket_error("Connect to NT LINK", error));
        }
        if writable.fd_count > 0 {
            return Ok(());
        }
        return Err(io::Error::other("NT LINK connection rejected. Close other headphone control apps and try again."));
    }
}

fn receive_loop(socket: SOCKET, sender: mpsc::Sender<ReaderMessage>, stop: Arc<AtomicBool>, received: Arc<AtomicU64>) {
    let mut parser = FrameParser::default();
    let mut buffer = [0u8; 4096];
    while !stop.load(Ordering::Relaxed) {
        let length = unsafe { recv(socket, buffer.as_mut_ptr().cast(), buffer.len() as i32, 0) };
        if length == 0 {
            if !stop.load(Ordering::Relaxed) {
                let _ = sender.send(ReaderMessage::Lost("Headphone disconnected.".into()));
            }
            return;
        }
        if length < 0 {
            let error = unsafe { WSAGetLastError() };
            if error == WSAEWOULDBLOCK {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            if !stop.load(Ordering::Relaxed) {
                let _ = sender.send(ReaderMessage::Lost(socket_error("Receive", error).to_string()));
            }
            return;
        }
        for frame in parser.feed(&buffer[..length as usize]) {
            received.fetch_add(1, Ordering::Relaxed);
            if sender.send(ReaderMessage::Frame(frame)).is_err() {
                return;
            }
        }
    }
}

fn last_socket_error(action: &str) -> io::Error {
    socket_error(action, unsafe { WSAGetLastError() })
}

fn socket_error(action: &str, code: i32) -> io::Error {
    io::Error::new(
        io::ErrorKind::Other,
        format!("{action}: {} (Bluetooth {code}).", io::Error::from_raw_os_error(code)),
    )
}
