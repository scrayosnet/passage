//! Starts the real binary with configurations that used to break it only once it was running.

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long anything here may take before the test gives up.
const PATIENCE: Duration = Duration::from_secs(30);

/// A running Passage, which is stopped with the test.
struct Passage(Child);

impl Drop for Passage {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Writes `yaml` to a file of its own.
fn config(name: &str, yaml: &str) -> String {
    let path = format!("{}/startup-{name}.yaml", env!("CARGO_TARGET_TMPDIR"));
    fs::write(&path, yaml).expect("writes the configuration");
    path
}

/// The binary with `config` and `variables`, and nothing else from the environment that it reads.
fn command(config: &str, variables: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_passage"));
    for (key, _) in std::env::vars() {
        if key.starts_with("PASSAGE_") || key.starts_with("OTEL_") {
            command.env_remove(key);
        }
    }
    // Away from the repository, whose `config` directory may hold the secret of a developer.
    command
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .env_remove("ENV_PREFIX")
        .env_remove("AUTH_SECRET_FILE")
        .env("CONFIG_FILE", config)
        .env("RUST_LOG", "info")
        .env("NO_COLOR", "1")
        .envs(variables.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Starts Passage on a free port and waits until it listens.
///
/// Another test may take the free port before Passage does, so it gets a few attempts.
fn start(config: &str, variables: &[(&str, &str)]) -> (Passage, SocketAddr) {
    let mut log = String::new();
    for _ in 0..5 {
        match try_start(config, variables) {
            Ok(started) => return started,
            Err(error) => log += &error,
        }
    }
    panic!("Passage did not start:\n{log}");
}

/// Starts Passage on a port that is free right now, or returns its log if it ends instead.
fn try_start(config: &str, variables: &[(&str, &str)]) -> Result<(Passage, SocketAddr), String> {
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port");
    let mut passage = Passage(
        command(config, variables)
            .env("PASSAGE_ADDRESS", port.to_string())
            .spawn()
            .expect("the binary starts"),
    );

    // The output is drained for as long as Passage runs, so that it never blocks on a full pipe.
    let output = passage.0.stdout.take().expect("is piped");
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let _ = sender.send(line);
        }
    });
    let mut log = String::new();
    while !log.contains("listening") {
        match lines.recv_timeout(PATIENCE) {
            Ok(line) => log = log + &line + "\n",
            Err(_) => return Err(log),
        }
    }
    Ok((passage, port))
}

/// Runs Passage with a configuration it has to refuse, and returns what it says.
fn refuse(config: &str, variables: &[(&str, &str)]) -> String {
    let mut child = command(config, variables)
        .env("PASSAGE_ADDRESS", "127.0.0.1:0")
        .spawn()
        .expect("the binary starts");
    let started = Instant::now();
    while child.try_wait().expect("can be waited for").is_none() {
        if started.elapsed() > PATIENCE {
            let _ = child.kill();
            panic!("Passage accepted the configuration");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("has ended");
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Asks for the status the way the server list does, and returns the raw answer.
fn status(address: SocketAddr) -> Vec<u8> {
    status_for(address, "localhost").expect("Passage answers")
}

/// The same for `hostname`, or an error if Passage hangs up instead.
fn status_for(address: SocketAddr, hostname: &str) -> std::io::Result<Vec<u8>> {
    let mut stream = TcpStream::connect(address).expect("connects");
    stream
        .set_read_timeout(Some(PATIENCE))
        .expect("sets the timeout");
    // Handshake: protocol 777, the hostname, port 25565, status. Then the status request.
    let length = u8::try_from(hostname.len()).expect("is short");
    let mut request = vec![length + 7, 0x00, 0x89, 0x06, length];
    request.extend(hostname.as_bytes());
    request.extend([0x63, 0xDD, 1, 1, 0]);
    stream.write_all(&request).expect("writes");

    // The length prefix says when the answer is complete.
    let mut length = 0;
    for shift in [0, 7, 14] {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        length |= usize::from(byte[0] & 0x7F) << shift;
        if byte[0] & 0x80 == 0 {
            break;
        }
    }
    let mut answer = vec![0; length];
    stream.read_exact(&mut answer)?;
    Ok(answer)
}

#[test]
fn the_example_configuration_starts() {
    start(
        concat!(env!("CARGO_MANIFEST_DIR"), "/config/example.yaml"),
        &[],
    );
}

#[test]
fn an_icon_may_be_larger_than_the_packets_of_clients() {
    let icon = "A".repeat(20_000);
    let path = config(
        "icon",
        &format!(
            "routes: [{{ status: {{ type: fixed, favicon: 'data:image/png;base64,{icon}' }} }}]"
        ),
    );
    let (_passage, address) = start(&path, &[]);
    let answer = String::from_utf8_lossy(&status(address)).into_owned();
    assert!(answer.contains(&icon));
}

#[test]
fn an_empty_secret_is_refused() {
    let path = config("secret", "auth_secret: ''");
    let error = refuse(&path, &[]);
    assert!(error.contains("auth_secret"), "{error}");

    let path = config("secret-variable", "auth_secret: something");
    let error = refuse(&path, &[("PASSAGE_AUTH_SECRET", "")]);
    assert!(error.contains("auth_secret"), "{error}");
}

#[test]
fn a_secret_file_that_is_no_text_is_refused() {
    let path = config("binary-secret", "timeout: 5");
    let secret = format!("{}/startup-binary-secret", env!("CARGO_TARGET_TMPDIR"));
    fs::write(&secret, b"secret\xFF").expect("writes the secret");
    let error = refuse(&path, &[("AUTH_SECRET_FILE", &secret)]);
    assert!(error.contains("UTF-8"), "{error}");

    fs::write(&secret, "geheím").expect("writes the secret");
    start(&path, &[("AUTH_SECRET_FILE", &secret)]);
}

#[cfg(feature = "sentry")]
#[test]
fn an_invalid_sentry_address_is_refused_without_a_panic() {
    let path = config(
        "sentry",
        "sentry: { address: 'https://sentry.example.net' }",
    );
    let error = refuse(&path, &[]);
    assert!(error.contains("sentry.address"), "{error}");
    assert!(!error.contains("panicked"), "{error}");

    // No address turns the reports off.
    start(&config("sentry-off", "sentry: { debug: false }"), &[]);
}

#[test]
fn a_configuration_file_that_does_not_exist_is_refused() {
    let error = refuse("config/does-not-exist.yaml", &[]);
    assert!(error.contains("does-not-exist"), "{error}");

    let path = config("secret-file", "timeout: 5");
    let variables = [("AUTH_SECRET_FILE", "does-not-exist")];
    let error = refuse(&path, &variables);
    assert!(error.contains("does-not-exist"), "{error}");
}

#[test]
fn an_empty_path_counts_as_unset() {
    // What `AUTH_SECRET_FILE: ${AUTH_SECRET_FILE}` in a compose file turns into.
    let path = config("empty-path", "timeout: 5");
    start(&path, &[("AUTH_SECRET_FILE", "")]);
}

#[test]
fn a_file_may_spell_fields_without_underscores() {
    let path = config("spelling", "maxpacketlength: 0");
    let error = refuse(&path, &[]);
    assert!(error.contains("max_packet_length"), "{error}");

    // The variable replaces the field of the file, although the two are spelled differently.
    start(&path, &[("PASSAGE_MAX_PACKET_LENGTH", "100")]);
}

#[test]
fn packets_of_clients_may_not_be_longer_than_configured() {
    let hostname = "a".repeat(100);
    let path = config("packet-length", "routes: [{ hostname: '' }]");
    let (_passage, address) = start(&path, &[]);
    status_for(address, &hostname).expect("is within the default limit");

    let (_passage, address) = start(&path, &[("PASSAGE_MAX_PACKET_LENGTH", "50")]);
    status_for(address, "localhost").expect("is short enough");
    let error = status_for(address, &hostname).expect_err("is too long");
    // A timeout would mean that Passage still waits for something.
    let ends = [ErrorKind::UnexpectedEof, ErrorKind::ConnectionReset];
    assert!(ends.contains(&error.kind()), "{error}");
}

#[test]
fn intervals_of_zero_are_refused_without_a_panic() {
    for (name, yaml) in [
        ("observer", "system_observer_interval: 0"),
        ("limiter", "rate_limiter: { duration: 0 }"),
        (
            "cache",
            "routes: [{ status: { type: http, address: 'http://127.0.0.1:1', cache_duration: 0 } }]",
        ),
        (
            "refresh",
            "routes: [{ discovery: { type: dns_discovery, domain: a, record_type: srv, refresh_interval: 0 } }]",
        ),
    ] {
        let error = refuse(&config(name, yaml), &[]);
        assert!(!error.contains("panicked"), "{name}: {error}");
    }
}

#[test]
fn packets_are_counted_and_exported_with_the_version() {
    // Stands in for an OpenTelemetry collector: it answers everything and keeps what it is sent.
    let collector = TcpListener::bind("127.0.0.1:0").expect("binds");
    let endpoint = format!(
        "http://{}/v1/metrics",
        collector.local_addr().expect("bound")
    );
    let (sender, exports) = mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in collector.incoming().map_while(Result::ok) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut export = Vec::new();
            // The connection is kept open by the exporter, so the end is a pause.
            let _ = stream.read_to_end(&mut export);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            let _ = sender.send(String::from_utf8_lossy(&export).into_owned());
        }
    });

    let path = config("metrics", "routes: [{ hostname: '' }]");
    let (_passage, address) = start(
        &path,
        &[
            ("PASSAGE_OTEL_METRICS_ADDRESS", &endpoint),
            ("OTEL_METRIC_EXPORT_INTERVAL", "200"),
        ],
    );
    status(address);

    let started = Instant::now();
    while started.elapsed() < PATIENCE {
        let export = exports
            .recv_timeout(PATIENCE)
            .expect("metrics are exported");
        if export.contains("packet_size") && export.contains("packet_bytes") {
            // Every metric starts with its name. The attributes follow with their length in front.
            for (name, other) in [
                ("packet_size", "packet_bytes"),
                ("packet_bytes", "packet_size"),
            ] {
                let (_, metric) = export.split_once(name).expect("is exported");
                let metric = metric.split(other).next().unwrap_or_default();
                assert!(metric.contains("\u{7}encoded"), "{name}: {metric}");
                assert!(metric.contains("\u{7}decoded"), "{name}: {metric}");
            }
            assert!(export.contains(passage_router::VERSION));
            return;
        }
    }
    panic!("the packets were never counted");
}
