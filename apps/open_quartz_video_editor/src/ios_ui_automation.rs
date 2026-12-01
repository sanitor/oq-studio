use std::{
    fs,
    io::{self, Read, Write},
    net::TcpStream,
    path::Path,
    thread,
    time::{Duration, Instant},
};

extern "C" {
    fn oq_ios_ui_automation_keep_awake(keep_awake: bool);
}

/// Relay automation through the development app container when CoreDevice
/// can reach the phone over Wi-Fi but cannot forward a loopback socket.
pub(super) fn start() -> io::Result<()> {
    let Some(run) = std::env::var_os("OPEN_QUARTZ_UI_DEVICE_RUN") else {
        return Ok(());
    };
    let Some(run) = run
        .to_str()
        .filter(|name| name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid automation run ID",
        ));
    };
    let home = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Missing iOS app container"))?;
    let dir = Path::new(&home)
        .join("Documents")
        .join(format!("oq-ui-{run}"));
    fs::create_dir_all(&dir)?;
    slint::Timer::single_shot(Duration::ZERO, || unsafe {
        oq_ios_ui_automation_keep_awake(true);
    });
    thread::Builder::new().name("ios-ui-automation".into()).spawn(move || {
        while dir.is_dir() {
            let Ok(entries) = fs::read_dir(&dir) else { break };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.file_name().and_then(|name| name.to_str()) == Some("end-run") {
                    let _ = fs::remove_dir_all(&dir);
                    let _ = slint::invoke_from_event_loop(|| unsafe {
                        oq_ios_ui_automation_keep_awake(false);
                    });
                    return;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some("ready") {
                    continue;
                }
                let _ = fs::remove_file(&path);
                let request = path.with_extension("http");
                let response = path.with_extension("response");
                let temporary = path.with_extension("pending");
                let result = fs::read(&request).and_then(|bytes| relay(&bytes));
                let _ = fs::remove_file(&request);
                let bytes = result.unwrap_or_else(|error| {
                    let message = format!("iOS UI automation could not relay a request: {error}");
                    format!("HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\n\r\n{message}", message.len()).into_bytes()
                });
                if fs::write(&temporary, bytes).is_ok() {
                    let _ = fs::rename(&temporary, &response);
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
    })?;
    Ok(())
}

fn relay(request: &[u8]) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut socket = loop {
        match TcpStream::connect("127.0.0.1:49182") {
            Ok(socket) => break socket,
            Err(error)
                if error.kind() == io::ErrorKind::ConnectionRefused
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error),
        }
    };
    socket.set_read_timeout(Some(Duration::from_secs(20)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    socket.write_all(request)?;
    let mut response = Vec::new();
    socket.read_to_end(&mut response)?;
    Ok(response)
}
