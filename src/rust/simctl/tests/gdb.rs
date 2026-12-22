//! F-GDB minimal RSP leaf evidence (ADR 0012): loopback TCP tests against the real
//! `simctl debug gdb` binary plus an auto-detected real GNU gdb client probe.
//!
//! Hermetic loopback tests cover handshake, 33-register `g`/`G`, `p`/`P`, RAM-only
//! `m`/`M`, breakpoints (`Z0`/`z0`, memory untouched), `s`/`c`, Ctrl-C (`S02`), guest exit
//! (`W00`), SMP thread selection (`H`), bad-checksum `-` without state mutation and `D`/`k`.
//! The real client probe runs gdb-multiarch/riscv gdb when present and skips honestly
//! (with a `SKIP` stderr note and gitignored evidence log) when no RISC-V capable gdb exists.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simir-gdb-test-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Minimal RV64 ELF with one PT_LOAD at `entry`.
fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + bytes.len()];
    b[0..4].copy_from_slice(b"\x7fELF");
    b[4] = 2;
    b[5] = 1;
    b[6] = 1;
    b[16..18].copy_from_slice(&2u16.to_le_bytes());
    b[18..20].copy_from_slice(&243u16.to_le_bytes());
    b[20..24].copy_from_slice(&1u32.to_le_bytes());
    b[24..32].copy_from_slice(&entry.to_le_bytes());
    b[32..40].copy_from_slice(&phoff.to_le_bytes());
    b[52..54].copy_from_slice(&64u16.to_le_bytes());
    b[54..56].copy_from_slice(&phentsize.to_le_bytes());
    b[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
    b[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    b[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    b[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    b[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(&bytes);
    b
}

/// addi a0,x0,5; addi a1,x0,7; lui t0,0x100; lui t1,0x5; addi t1,t1,0x555;
/// sw t1,0(t0); jal x0,0. Instruction addresses: 0,4,8,c,10,14,18.
fn probe_elf() -> Vec<u8> {
    tiny_elf(
        0x8000_0000,
        &[
            0x0050_0513,
            0x0070_0593,
            0x0010_02b7,
            0x0000_5337,
            0x5553_0313,
            0x0062_a023,
            0x0000_006f,
        ],
    )
}

/// jal x0,0: spins forever until interrupted or killed.
fn spin_elf() -> Vec<u8> {
    tiny_elf(0x8000_0000, &[0x0000_006f])
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

fn frame(payload: &str) -> Vec<u8> {
    let sum = checksum(payload.as_bytes());
    format!("${payload}#{sum:02x}").into_bytes()
}

fn hex_le64(value: u64) -> String {
    value
        .to_le_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn reg_from_g(g: &str, index: usize) -> u64 {
    assert_eq!(g.len(), 528, "g payload must be 33 64-bit registers");
    let slice = &g[index * 16..(index + 1) * 16];
    let bytes: Vec<u8> = (0..8)
        .map(|i| u8::from_str_radix(&slice[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    u64::from_le_bytes(bytes.try_into().unwrap())
}

struct Client {
    stream: TcpStream,
}

impl Client {
    fn read_byte(&mut self) -> u8 {
        let mut byte = [0u8; 1];
        self.stream.read_exact(&mut byte).unwrap();
        byte[0]
    }

    fn read_frame(&mut self) -> String {
        loop {
            let byte = self.read_byte();
            if byte == b'$' {
                break;
            }
            assert!(
                byte == b'+' || byte == b'-',
                "unexpected byte {byte:#x} while waiting for '$'"
            );
        }
        let mut body = Vec::new();
        loop {
            let byte = self.read_byte();
            if byte == b'#' {
                break;
            }
            body.push(byte);
        }
        let hi = self.read_byte();
        let lo = self.read_byte();
        let text = format!("{}{}", hi as char, lo as char);
        let expected = u8::from_str_radix(&text, 16).unwrap();
        assert_eq!(expected, checksum(&body), "server checksum mismatch");
        String::from_utf8(body).unwrap()
    }

    fn command(&mut self, payload: &str) -> String {
        self.stream.write_all(&frame(payload)).unwrap();
        let ack = self.read_byte();
        assert_eq!(ack, b'+', "expected '+' ack for {payload}");
        self.read_frame()
    }

    fn start_command(&mut self, payload: &str) {
        self.stream.write_all(&frame(payload)).unwrap();
        let ack = self.read_byte();
        assert_eq!(ack, b'+', "expected '+' ack for {payload}");
    }

    fn expect_bad_frame(&mut self, raw: &[u8]) {
        self.stream.write_all(raw).unwrap();
        let byte = self.read_byte();
        assert_eq!(byte, b'-', "bad frame must be NAKed with '-'");
    }

    fn expect_eof(&mut self) {
        let mut byte = [0u8; 1];
        assert_eq!(self.stream.read(&mut byte).unwrap(), 0, "expected EOF");
    }
}

struct Server {
    child: Child,
    port: u16,
    stderr: JoinHandle<String>,
}

impl Server {
    fn spawn(elf: &Path, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_simctl"))
            .arg("debug")
            .arg("gdb")
            .arg(elf)
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn simctl debug gdb");
        let stderr = child.stderr.take().unwrap();
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(
            line.contains("gdb server listening on 127.0.0.1:"),
            "unexpected first stderr line: {line:?}"
        );
        let port = line
            .trim()
            .rsplit(':')
            .next()
            .unwrap()
            .parse::<u16>()
            .expect("listening port");
        assert_ne!(port, 0, "server must print the bound port");
        let stderr = std::thread::spawn(move || {
            let mut rest = String::new();
            reader.read_to_string(&mut rest).ok();
            rest
        });
        Self {
            child,
            port,
            stderr,
        }
    }

    fn connect(&self) -> Client {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).expect("connect gdb server");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        Client { stream }
    }

    fn finish(mut self) -> String {
        let status = self.child.wait().expect("wait simctl debug gdb");
        let rest = self.stderr.join().unwrap();
        assert_eq!(
            status.code(),
            Some(0),
            "gdb server must exit 0; remaining stderr: {rest}"
        );
        rest
    }
}

#[test]
fn gdb_server_serves_minimal_rsp_over_loopback() {
    let dir = tmp_dir("protocol");
    let elf = dir.join("probe.elf");
    fs::write(&elf, probe_elf()).unwrap();
    let server = Server::spawn(&elf, &["--port", "0"]);
    let mut client = server.connect();

    let supported = client.command("qSupported:multiprocess+;swbreak+;hwbreak+");
    assert!(
        supported.contains("PacketSize=1000"),
        "qSupported reply: {supported}"
    );
    assert!(supported.contains("swbreak+"), "{supported}");
    assert!(supported.contains("hwbreak-"), "{supported}");
    assert_eq!(client.command("?"), "S05");
    assert_eq!(client.command("qAttached"), "1");
    assert_eq!(client.command("qC"), "QC1");
    assert_eq!(client.command("qfThreadInfo"), "m1");
    assert_eq!(client.command("qsThreadInfo"), "l");
    assert_eq!(client.command("T1"), "OK");
    assert_eq!(client.command("T2"), "E01");
    assert_eq!(client.command("vMustReplyEmpty"), "");
    assert_eq!(client.command("qXfer:features:read:target.xml:0,fff"), "");
    assert_eq!(client.command("Hg"), "E01");
    assert_eq!(client.command("Hg0"), "OK");
    assert_eq!(client.command("Hg-1"), "OK");
    assert_eq!(client.command("Hc1"), "OK");
    assert_eq!(client.command("Hg2"), "E01");

    // 33-register g packet: x0..x31 + pc, 64-bit little-endian.
    let g = client.command("g");
    assert_eq!(g.len(), 528);
    assert_eq!(reg_from_g(&g, 0), 0);
    assert_eq!(reg_from_g(&g, 10), 0);
    assert_eq!(reg_from_g(&g, 11), 0);
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);

    // Single-register p/P access.
    assert_eq!(client.command("p0"), hex_le64(0));
    assert_eq!(client.command("pa"), hex_le64(0));
    assert_eq!(client.command("p20"), hex_le64(0x8000_0000));
    assert_eq!(client.command("p21"), "E01");
    assert_eq!(client.command("pzz"), "E01");
    assert_eq!(client.command(&format!("Pb={}", hex_le64(42))), "OK");
    assert_eq!(reg_from_g(&client.command("g"), 11), 42);
    assert_eq!(client.command(&format!("P2a={}", hex_le64(1))), "E01");
    assert_eq!(client.command("Pzbad"), "E01");

    // Memory access is RAM only and bounded to 1024 bytes.
    assert_eq!(client.command("m80000000,4"), "13055000");
    assert_eq!(client.command("M80000100,4:deadbeef"), "OK");
    assert_eq!(client.command("m80000100,4"), "deadbeef");
    assert_eq!(client.command("m00100000,4"), "E14"); // test-exit window is not RAM
    assert_eq!(client.command("m90000000,4"), "E14"); // unmapped
    assert_eq!(client.command("m80000000,401"), "E14"); // over chunk limit
    assert_eq!(client.command("M80000100,401:00"), "E14");
    assert_eq!(client.command("mzz"), "E01");
    assert_eq!(client.command("M80000100,4:zzzz"), "E01");
    assert_eq!(client.command("M80000100,2:deadbeef"), "E01");
    // Binary `X` writes are unsupported (empty packet), not malformed (`E01`).
    assert_eq!(client.command("X80000100,4:test"), "");
    assert_eq!(client.command("m80000100,4"), "deadbeef");

    // Full G write: a0=9 and pc back at entry; everything else zeroed.
    let mut payload = String::new();
    for index in 0..33usize {
        let value = match index {
            10 => 9,
            32 => 0x8000_0000,
            _ => 0,
        };
        payload.push_str(&hex_le64(value));
    }
    assert_eq!(client.command(&format!("G{payload}")), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 10), 9);
    assert_eq!(reg_from_g(&g, 11), 0);
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);
    assert_eq!(client.command("G00"), "E01");

    // Software breakpoints are tracked by address and never patch guest memory.
    assert_eq!(client.command("Z0,8000000c,4"), "OK");
    assert_eq!(client.command("Z1,80000000,4"), ""); // hardware breakpoint unsupported
    assert_eq!(client.command("Z0,80000000,1"), ""); // unsupported kind
    assert_eq!(client.command("Zbogus"), "E01");
    assert_eq!(client.command("c"), "T05swbreak:;");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_000c);
    assert_eq!(
        reg_from_g(&g, 6),
        0,
        "breakpoint must stop before executing"
    );
    assert_eq!(client.command("m8000000c,4"), "37530000");
    assert_eq!(client.command("z0,8000000c,4"), "OK");

    // Single-step executes exactly one instruction.
    assert_eq!(client.command("s"), "S05");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0010);
    assert_eq!(reg_from_g(&g, 6), 0x5000);

    // Bad checksum frames are NAKed and never mutate state.
    client.expect_bad_frame(b"$s#00");
    assert_eq!(reg_from_g(&client.command("g"), 32), 0x8000_0010);

    // Continue to guest exit: W00.
    assert_eq!(client.command("c"), "W00");
    assert_eq!(client.command("?"), "S05");
    assert_eq!(client.command("D"), "OK");
    server.finish();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn gdb_server_handles_guest_exit_smp_ctrl_c_and_kill() {
    let dir = tmp_dir("smp");
    let probe = dir.join("probe.elf");
    let spin = dir.join("spin.elf");
    fs::write(&probe, probe_elf()).unwrap();
    fs::write(&spin, spin_elf()).unwrap();

    // SMP: Hg selects a hart for g/G and single-step; continue still round-robins to exit.
    let server = Server::spawn(&probe, &["--harts", "2", "--port", "0"]);
    let mut client = server.connect();
    assert_eq!(client.command("Hg1"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 10), 0, "hart 0 starts with a0 = hartid 0");
    assert_eq!(client.command("Hg2"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 10), 1, "hart 1 starts with a0 = hartid 1");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);
    assert_eq!(client.command("Hg3"), "E01");

    // `s` steps the selected hart and leaves the other hart untouched.
    assert_eq!(client.command("Hg2"), "OK");
    assert_eq!(client.command("s"), "S05");
    let g = client.command("g");
    assert_eq!(
        reg_from_g(&g, 32),
        0x8000_0004,
        "hart 1 stepped one instruction"
    );
    assert_eq!(reg_from_g(&g, 10), 5, "addi a0,x0,5 ran on hart 1");
    assert_eq!(client.command("Hg1"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000, "hart 0 was not stepped");
    assert_eq!(reg_from_g(&g, 10), 0);
    // `s <addr>` sets the selected hart's pc first, then steps that hart.
    assert_eq!(client.command("s80000000"), "S05");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0004);
    assert_eq!(reg_from_g(&g, 10), 5);
    assert_eq!(client.command("Hg2"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0004);

    assert_eq!(client.command("c"), "W00");
    assert_eq!(client.command("D"), "OK");
    server.finish();

    // Continue a spinning guest, interrupt with Ctrl-C (S02), then kill (k, no reply).
    let server = Server::spawn(&spin, &["--harts", "2", "--port", "0"]);
    let mut client = server.connect();
    assert_eq!(client.command("Z0,80000000,4"), "OK");
    assert_eq!(client.command("c"), "T05swbreak:;");
    assert_eq!(client.command("z0,80000000,4"), "OK");
    client.start_command("c");
    client.stream.write_all(&[0x03]).unwrap();
    assert_eq!(client.read_frame(), "S02");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);
    client.stream.write_all(&frame("k")).unwrap();
    client.expect_eof();
    server.finish();
    fs::remove_dir_all(&dir).unwrap();
}

fn find_riscv_gdb() -> Option<&'static str> {
    for candidate in [
        "riscv64-unknown-elf-gdb",
        "riscv64-linux-gnu-gdb",
        "gdb-multiarch",
        "gdb",
    ] {
        let Ok(output) = Command::new(candidate)
            .args([
                "--batch",
                "--nx",
                "-ex",
                "set architecture riscv:rv64",
                "-ex",
                "show architecture",
            ])
            .output()
        else {
            continue;
        };
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if output.status.success()
            && combined.contains("riscv:rv64")
            && !combined.contains("Undefined item")
        {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn real_gdb_client_debugs_the_guest_when_available() {
    let Some(gdb) = find_riscv_gdb() else {
        eprintln!(
            "SKIP real_gdb_client_debugs_the_guest_when_available: no RISC-V capable gdb client on PATH"
        );
        return;
    };
    let dir = tmp_dir("real-gdb");
    let elf = dir.join("probe.elf");
    fs::write(&elf, probe_elf()).unwrap();
    let server = Server::spawn(&elf, &["--port", "0"]);
    let output = Command::new(gdb)
        .args([
            "--batch",
            "--nx",
            "-ex",
            "set architecture riscv:rv64",
            "-ex",
            "set confirm off",
            "-ex",
            &format!("target remote 127.0.0.1:{}", server.port),
            "-ex",
            "break *0x8000000c",
            "-ex",
            "continue",
            "-ex",
            "info registers pc",
            "-ex",
            "x/1xw 0x80000000",
            "-ex",
            "si",
            "-ex",
            "info registers pc a0",
            "-ex",
            "detach",
        ])
        .output()
        .expect("spawn real gdb");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "real gdb failed ({gdb}):\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("0x8000000c"),
        "real gdb breakpoint did not stop at 0x8000000c:\n{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("0x00500513"),
        "real gdb memory read failed:\n{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("0x80000010"),
        "real gdb single-step did not advance pc:\n{stdout}\n{stderr}"
    );
    let server_stderr = server.finish();
    eprintln!(
        "REAL_GDB_EVIDENCE client={gdb} server_stderr={server_stderr:?} gdb_stdout:\n{stdout}"
    );
    fs::remove_dir_all(&dir).unwrap();
}
