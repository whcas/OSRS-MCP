//! End-to-end tests that run `osrs-mcp serve` as a child process and speak raw
//! newline-delimited JSON-RPC over its stdio, as an MCP client would.
//!
//! These prove that stdout carries nothing but protocol messages and that the
//! server exits cleanly when the client closes its input.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(20);

/// A running server process, killed on drop so a failing test cannot leak it.
///
/// Both output pipes are read by dedicated threads that forward every line (or
/// read error) over a channel and drop their sender at end of file. A
/// disconnected channel therefore means the pipe reached EOF, which lets
/// `close_and_wait` account for every byte the server wrote.
struct ServerProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Receiver<io::Result<String>>,
    stderr: Receiver<io::Result<String>>,
}

/// Forwards each line of `pipe` to the returned channel until EOF or error.
fn forward_lines(pipe: impl Read + Send + 'static) -> Receiver<io::Result<String>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let failed = line.is_err();
            if sender.send(line).is_err() || failed {
                break;
            }
        }
    });
    receiver
}

/// Collects everything left on `lines` until EOF, within a bounded wait.
fn drain_to_eof(lines: &Receiver<io::Result<String>>, name: &str) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut collected = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(remaining) {
            Ok(Ok(line)) => collected.push(line),
            Ok(Err(error)) => panic!("reading {name} failed: {error}"),
            Err(RecvTimeoutError::Disconnected) => return collected,
            Err(RecvTimeoutError::Timeout) => panic!("{name} did not reach EOF in time"),
        }
    }
}

impl ServerProcess {
    fn start() -> Self {
        Self::spawn(Command::new(env!("CARGO_BIN_EXE_osrs-mcp")).env("OSRS_MCP_METRICS", "0"))
    }

    fn spawn(command: &mut Command) -> Self {
        let mut child = command
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("binary should start");
        let stdin = child.stdin.take();
        let stdout = forward_lines(child.stdout.take().expect("piped stdout"));
        let stderr = forward_lines(child.stderr.take().expect("piped stderr"));

        Self {
            child,
            stdin,
            stdout,
            stderr,
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{message}").expect("write request");
        stdin.flush().expect("flush request");
    }

    /// Reads the next stdout line, asserting that it is a JSON-RPC 2.0 message.
    fn receive(&self) -> Value {
        let line = self
            .stdout
            .recv_timeout(TIMEOUT)
            .expect("server should answer in time")
            .expect("stdout should be readable");
        parse_json_rpc(&line)
    }

    /// Closes stdin, waits for exit and for both pipes to reach EOF.
    ///
    /// Returns the exit status, every JSON-RPC message still on stdout (each
    /// line is validated, so stray non-protocol output fails here) and all of
    /// stderr.
    fn close_and_wait(&mut self) -> (ExitStatus, Vec<Value>, String) {
        drop(self.stdin.take());
        let status = wait_with_timeout(&mut self.child);
        let leftover = drain_to_eof(&self.stdout, "stdout")
            .iter()
            .map(|line| parse_json_rpc(line))
            .collect();
        let stderr = drain_to_eof(&self.stderr, "stderr").join("\n");
        (status, leftover, stderr)
    }
}

/// Parses a stdout line, failing the test unless it is a JSON-RPC 2.0 message.
fn parse_json_rpc(line: &str) -> Value {
    let message: Value = serde_json::from_str(line)
        .unwrap_or_else(|error| panic!("stdout line is not JSON ({error}): {line:?}"));
    assert_eq!(message["jsonrpc"], "2.0", "not JSON-RPC: {line:?}");
    message
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_with_timeout(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "server did not exit after stdin closed"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn initialize_request() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "stdio-test", "version": "0.0.0" }
        }
    })
}

/// Names in a `tools/list` response, in the order the server listed them.
fn tool_names(response: &Value) -> Vec<&str> {
    response["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect()
}

#[test]
fn serves_server_info_over_stdio_with_a_clean_stdout() {
    let mut server = ServerProcess::start();

    server.send(&initialize_request());
    let init = server.receive();
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "osrs-mcp");

    server.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    server.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let tools = server.receive();
    assert_eq!(tools["id"], 2);
    assert!(
        tool_names(&tools).contains(&"server_info"),
        "tools: {tools}"
    );

    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "server_info", "arguments": {} }
    }));
    let call = server.receive();
    assert_eq!(call["id"], 3);
    assert_eq!(
        call["result"]["structuredContent"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    let (status, remaining, stderr) = server.close_and_wait();
    assert!(
        status.success(),
        "exit status: {status:?}, stderr: {stderr}"
    );
    assert!(remaining.is_empty(), "unexpected stdout: {remaining:?}");
}

#[test]
fn diagnostics_go_to_stderr_and_never_to_stdout() {
    let mut server = ServerProcess::start();

    server.send(&initialize_request());
    let _ = server.receive();

    let (status, remaining, stderr) = server.close_and_wait();
    assert!(status.success(), "exit status: {status:?}");
    assert!(
        stderr.contains("serving MCP on stdio"),
        "startup diagnostic should be on stderr: {stderr:?}"
    );
    assert!(remaining.is_empty(), "unexpected stdout: {remaining:?}");
}

#[test]
fn malformed_input_is_skipped_without_polluting_stdout() {
    let mut server = ServerProcess::start();

    // Not JSON at all, before the handshake, then a truncated object after it.
    server
        .stdin
        .as_mut()
        .expect("stdin open")
        .write_all(b"this is not json\n")
        .expect("write garbage");
    server.send(&initialize_request());
    assert_eq!(server.receive()["id"], 1);
    server.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    server
        .stdin
        .as_mut()
        .expect("stdin open")
        .write_all(b"{\"broken\":\n")
        .expect("write truncated JSON");
    server.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let tools = server.receive();
    assert_eq!(tools["id"], 2, "server should keep serving: {tools}");
    assert!(
        tool_names(&tools).contains(&"server_info"),
        "tools: {tools}"
    );

    let (status, leftover, stderr) = server.close_and_wait();
    assert!(
        status.success(),
        "exit status: {status:?}, stderr: {stderr}"
    );
    assert!(leftover.is_empty(), "unexpected stdout: {leftover:?}");
}

#[cfg(unix)]
mod metrics {
    use super::*;
    use std::path::Path;

    fn client(home: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"));
        command
            .env("HOME", home)
            .env_remove("OSRS_MCP_METRICS")
            .env_remove("OSRS_MCP_WIKI_DB")
            .env_remove("OSRS_MCP_WIKI_QUEUE_WRITES")
            .env_remove("OSRS_MCP_GAP_REPORTS")
            .env_remove("OSRS_MCP_GAP_REPORT_WRITES");
        command
    }

    fn exercise(command: &mut Command) {
        let mut server = ServerProcess::spawn(command);
        server.send(&initialize_request());
        assert_eq!(server.receive()["id"], 1);
        server.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        server.send(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        assert!(tool_names(&server.receive()).contains(&"server_info"));

        for (id, name) in [(3, "server_info"), (4, "wiki_status"), (5, "private-tool")] {
            let arguments = if id == 5 {
                json!({"query":"private-query"})
            } else {
                json!({})
            };
            server.send(&json!({
                "jsonrpc":"2.0", "id": id, "method":"tools/call",
                "params":{"name":name,"arguments":arguments}
            }));
            let reply = server.receive();
            assert_eq!(reply["id"], id);
            match id {
                3 => assert_eq!(reply["result"]["structuredContent"]["read_only"], true),
                4 => assert_eq!(reply["result"]["isError"], true),
                _ => assert!(reply["error"].is_object()),
            }
        }
        let (status, remaining, stderr) = server.close_and_wait();
        assert!(status.success() && remaining.is_empty());
        assert!(!stderr.contains("private-tool"));
    }

    #[test]
    fn calls_survive_restarts_and_are_visible_from_another_directory() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".osrs-mcp/metrics.sqlite3");
        exercise(&mut client(home.path()));
        exercise(&mut client(home.path()));
        exercise(client(home.path()).env("OSRS_MCP_METRICS", "0"));

        let rows = osrs_mcp::metrics::summary(&path, std::time::SystemTime::now(), 30).unwrap();
        assert_eq!(rows.len(), 3);
        for row in rows {
            assert_eq!(row.calls, 2);
            match row.tool.as_str() {
                "server_info" => assert_eq!(row.successes, 2),
                "wiki_status" => assert_eq!(row.tool_errors, 2),
                "<unknown>" => {
                    assert_eq!(row.protocol_errors, 2);
                    assert_eq!(row.mean_bytes, None);
                }
                _ => panic!("unexpected tool name"),
            }
        }
        let output = client(home.path())
            .current_dir(home.path())
            .args(["metrics", "summary", "--since", "30d"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let report = String::from_utf8(output.stdout).unwrap();
        assert!(report.contains("server_info") && report.contains("wiki_status"));
        let data = std::fs::read(path).unwrap();
        for secret in [
            "private-tool",
            "private-query",
            "structuredContent",
            "stdio-test",
        ] {
            assert!(!data.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
    }

    #[test]
    fn opting_out_creates_nothing_and_storage_failure_preserves_responses() {
        let home = tempfile::tempdir().unwrap();
        exercise(client(home.path()).env("OSRS_MCP_METRICS", "0"));
        let directory = home.path().join(".osrs-mcp");
        assert!(!directory.exists());
        std::fs::write(&directory, "occupied").unwrap();
        exercise(&mut client(home.path()));
        assert_eq!(std::fs::read_to_string(directory).unwrap(), "occupied");
    }
}

#[test]
fn configured_gap_file_accepts_reports_until_explicitly_disabled() {
    let directory = tempfile::tempdir().unwrap();
    let reports = directory.path().join("gaps.sqlite");
    for enabled in [true, false] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"));
        command
            .env("OSRS_MCP_METRICS", "0")
            .env("OSRS_MCP_GAP_REPORTS", &reports)
            .env_remove("OSRS_MCP_GAP_REPORT_WRITES")
            .env_remove("OSRS_MCP_WIKI_DB")
            .env_remove("OSRS_MCP_WIKI_QUEUE");
        if !enabled {
            command.env("OSRS_MCP_GAP_REPORT_WRITES", "0");
        }
        let mut server = ServerProcess::spawn(&mut command);
        server.send(&initialize_request());
        assert_eq!(server.receive()["id"], 1);
        server.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        server.send(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        assert_eq!(
            tool_names(&server.receive()).contains(&"report_gap"),
            enabled
        );
        server.send(&json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"report_gap","arguments":{
                "kind":"missing_capability","task":"plan a route","needed":"travel times"
            }}
        }));
        let reply = server.receive();
        if enabled {
            assert_eq!(reply["result"]["structuredContent"]["times_reported"], 1);
        } else {
            assert!(reply["error"].is_object());
        }
        let (status, remaining, _) = server.close_and_wait();
        assert!(status.success() && remaining.is_empty());
        assert!(reports.is_file());
    }
}

#[test]
fn account_directories_are_read_from_the_environment() {
    let export = tempfile::tempdir().unwrap();
    std::fs::write(
        export.path().join("character.json"),
        include_str!(
            "../crates/character-data/tests/fixtures/runelite_export/character.synthetic.json"
        ),
    )
    .unwrap();
    let data_sync = tempfile::tempdir().unwrap();
    std::fs::write(
        data_sync.path().join("progress.json"),
        include_str!("../crates/character-data/tests/fixtures/data_sync/progress.synthetic.json"),
    )
    .unwrap();
    let mut server = ServerProcess::spawn(
        Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
            .env("OSRS_MCP_METRICS", "0")
            .env("OSRS_MCP_RUNELITE_EXPORT_DIR", export.path())
            .env("OSRS_MCP_DATA_SYNC_DIR", data_sync.path()),
    );
    server.send(&initialize_request());
    assert_eq!(server.receive()["id"], 1);
    server.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));

    for (id, tool) in [(2, "character_summary"), (3, "combat_achievements")] {
        server.send(&json!({
            "jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":tool,"arguments":{}}
        }));
        let reply = server.receive();
        assert_eq!(reply["result"]["isError"], false, "{tool}: {reply}");
    }
    let (status, remaining, _) = server.close_and_wait();
    assert!(status.success() && remaining.is_empty());
}
