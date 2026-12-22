//! F-GDB minimal RSP leaf evidence (ADR 0012): loopback TCP tests against the real
//! `simctl debug gdb` binary plus an auto-detected real GNU gdb client probe.
//!
//! Hermetic loopback tests cover handshake, `target.xml` + CSR `p`/`P` (read-only CSRs
//! fail closed), RAM/MMIO `m`/`M` (read-only device peeks, no side effects), virtual-address
//! memory via a read-only page-table walk (no A/D write-back), trap stop semantics with
//! mapped signals and CSR stop reasons, `monitor` commands, breakpoints (`Z0`/`z0`, memory
//! untouched), `s`/`c`/`vCont`, Ctrl-C (`T02`), guest exit (`W00`), SMP all-stop with
//! per-hart reasons (`thread:<tid>`, `qC`, `qThreadExtraInfo`), bad-checksum `-` without
//! state mutation and `D`/`k`, plus `--checkpoint-out`/`--checkpoint-in` breakpoint snapshot
//! reproducibility.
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

/// Sets `mtvec` to a handler at 0x80000010 that writes pass to test-exit, then executes a
/// zero word (illegal instruction) at 0x8000000c.
fn trap_elf() -> Vec<u8> {
    tiny_elf(
        0x8000_0000,
        &[
            0x0000_0297, // auipc t0,0
            0x0102_8293, // addi t0,t0,16
            0x3052_9073, // csrw mtvec,t0
            0x0000_0000, // illegal instruction
            0x0010_0337, // lui t1,0x100 (test-exit address)
            0x0000_53b7, // lui t2,5
            0x5553_8393, // addi t2,t2,0x555 -> 0x5555
            0x0073_2023, // sw t2,0(t1)
            0x0000_006f, // jal x0,0
        ],
    )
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

/// 33 architectural registers plus the 51 CSRs declared in `target.xml`.
const REGISTER_COUNT: usize = 84;

fn reg_from_g(g: &str, index: usize) -> u64 {
    assert_eq!(
        g.len(),
        REGISTER_COUNT * 16,
        "g payload must be {REGISTER_COUNT} 64-bit registers"
    );
    let slice = &g[index * 16..(index + 1) * 16];
    let bytes: Vec<u8> = (0..8)
        .map(|i| u8::from_str_radix(&slice[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    u64::from_le_bytes(bytes.try_into().unwrap())
}

fn u64_from_hex_le(text: &str) -> u64 {
    let bytes: Vec<u8> = (0..8)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    u64::from_le_bytes(bytes.try_into().unwrap())
}

fn decode_hex_text(text: &str) -> String {
    let bytes: Vec<u8> = (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}

fn qrcmd(command: &str) -> String {
    let hex: String = command.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("qRcmd,{hex}")
}

fn read_target_xml(client: &mut Client) -> String {
    let mut xml = String::new();
    loop {
        let reply = client.command(&format!(
            "qXfer:features:read:target.xml:{:x},1000",
            xml.len()
        ));
        let (prefix, chunk) = reply.split_at(1);
        xml.push_str(chunk);
        match prefix {
            "m" => continue,
            "l" => break,
            other => panic!("unexpected qXfer prefix {other:?}"),
        }
    }
    xml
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
    assert!(supported.contains("qXfer:features:read+"), "{supported}");
    assert!(supported.contains("vContSupported+"), "{supported}");
    assert_eq!(client.command("?"), "T05thread:1;");
    assert_eq!(client.command("qAttached"), "1");
    assert_eq!(client.command("qC"), "QC1");
    assert_eq!(client.command("qfThreadInfo"), "m1");
    assert_eq!(client.command("qsThreadInfo"), "l");
    assert_eq!(client.command("T1"), "OK");
    assert_eq!(client.command("T2"), "E01");
    assert_eq!(client.command("vMustReplyEmpty"), "");
    assert_eq!(client.command("vCont?"), "vCont;c;C;s;S");
    assert_eq!(client.command("vCont;t"), "");
    let extra = decode_hex_text(&client.command("qThreadExtraInfo,1"));
    assert!(
        extra.contains("hart 0") && extra.contains("stopped"),
        "{extra}"
    );
    assert_eq!(client.command("qThreadExtraInfo,2"), "E01");

    // Target description advertises the core registers and implemented CSRs.
    let xml = read_target_xml(&mut client);
    for needle in [
        "<architecture>riscv:rv64</architecture>",
        "org.gnu.gdb.riscv.cpu",
        "org.gnu.gdb.riscv.csr",
        "name=\"a0\"",
        "name=\"pc\"",
        "name=\"mstatus\"",
        "name=\"mepc\"",
    ] {
        assert!(xml.contains(needle), "target.xml missing {needle}");
    }
    let chunk = client.command("qXfer:features:read:target.xml:0,10");
    assert!(chunk.starts_with('m'), "chunk reply: {chunk}");
    assert_eq!(
        client.command("qXfer:features:read:target.xml:ffff,10"),
        "E00"
    );
    assert_eq!(client.command("qXfer:features:read:target.xml:0,zz"), "E00");
    assert_eq!(client.command("qXfer:memory-map:read::0,10"), "");

    assert_eq!(client.command("Hg"), "E01");
    assert_eq!(client.command("Hg0"), "OK");
    assert_eq!(client.command("Hg-1"), "OK");
    assert_eq!(client.command("Hc1"), "OK");
    assert_eq!(client.command("Hg2"), "E01");

    // 84-register g packet: x0..x31, pc, then the 51 disclosed CSRs (LE 64-bit).
    let g = client.command("g");
    assert_eq!(g.len(), REGISTER_COUNT * 16);
    assert_eq!(reg_from_g(&g, 0), 0);
    assert_eq!(reg_from_g(&g, 10), 0);
    assert_eq!(reg_from_g(&g, 11), 0);
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);

    // Single-register p/P access for core registers and CSRs.
    assert_eq!(client.command("p0"), hex_le64(0));
    assert_eq!(client.command("pa"), hex_le64(0));
    assert_eq!(client.command("p20"), hex_le64(0x8000_0000));
    assert_eq!(
        client.command("p21"),
        hex_le64(0),
        "fflags CSR starts at zero"
    );
    assert_eq!(client.command("p2e"), hex_le64(reg_from_g(&g, 0x2e)));
    assert_eq!(client.command("p38"), hex_le64(0), "mepc starts at zero");
    assert_eq!(
        client.command("p50"),
        hex_le64(reg_from_g(&g, 0x50)),
        "mvendorid is readable"
    );
    assert_eq!(client.command("p54"), "E01"); // beyond the disclosed registers
    assert_eq!(client.command("pzz"), "E01");
    assert_eq!(client.command(&format!("Pb={}", hex_le64(42))), "OK");
    assert_eq!(reg_from_g(&client.command("g"), 11), 42);
    assert_eq!(
        client.command(&format!("P38={}", hex_le64(0x1234))),
        "OK",
        "mepc is writable via P"
    );
    assert_eq!(client.command("p38"), hex_le64(0x1234));
    assert_eq!(
        client.command(&format!("P50={}", hex_le64(1))),
        "E01",
        "read-only CSR write must fail closed"
    );
    assert_eq!(client.command(&format!("P54={}", hex_le64(1))), "E01");
    assert_eq!(client.command("Pzbad"), "E01");

    // Memory by default goes through virtual translation (bare here = identity) and
    // debug peeks: RAM plus side-effect-free MMIO; test-exit and unmapped fail closed.
    assert_eq!(client.command("m80000000,4"), "13055000");
    assert_eq!(client.command("M80000100,4:deadbeef"), "OK");
    assert_eq!(client.command("m80000100,4"), "deadbeef");
    assert_eq!(client.command("m00100000,4"), "E14"); // test-exit window is not peekable
    assert_eq!(client.command("m90000000,4"), "E14"); // unmapped
    assert_eq!(client.command("m80000000,401"), "E14"); // over chunk limit
    assert_eq!(client.command("M80000100,401:00"), "E14");
    assert_eq!(client.command("mzz"), "E01");
    assert_eq!(client.command("M80000100,4:zzzz"), "E01");
    assert_eq!(client.command("M80000100,2:deadbeef"), "E01");
    assert_eq!(
        client.command("m10000005,1"),
        "60",
        "UART LSR is readable without side effects"
    );
    // Binary `X` writes are unsupported (empty packet), not malformed (`E01`).
    assert_eq!(client.command("X80000100,4:test"), "");
    assert_eq!(client.command("m80000100,4"), "deadbeef");

    // Full G write: a0=9 and pc back at entry; CSR values echoed from g are preserved
    // (read-only CSRs must match current values, so a modified mhartid fails closed).
    let current = client.command("g");
    let mut base: Vec<u64> = (0..REGISTER_COUNT)
        .map(|index| reg_from_g(&current, index))
        .collect();
    for value in base.iter_mut().take(32) {
        *value = 0;
    }
    base[10] = 9;
    base[32] = 0x8000_0000;
    let payload: String = base.iter().map(|value| hex_le64(*value)).collect();
    assert_eq!(client.command(&format!("G{payload}")), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 10), 9);
    assert_eq!(reg_from_g(&g, 11), 0);
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);
    assert_eq!(
        reg_from_g(&g, 0x38),
        0x1234,
        "G preserves the CSR values it was given"
    );
    let mut bad = base.clone();
    bad[10] = 5;
    bad[0x53] = 1; // mhartid is read-only
    let bad_payload: String = bad.iter().map(|value| hex_le64(*value)).collect();
    assert_eq!(client.command(&format!("G{bad_payload}")), "E01");
    assert_eq!(
        client.command("pa"),
        hex_le64(9),
        "failed G must not partially write registers"
    );
    assert_eq!(client.command("G00"), "E01");

    // Software breakpoints are tracked by address and never patch guest memory.
    assert_eq!(client.command("Z0,8000000c,4"), "OK");
    assert_eq!(client.command("Z1,80000000,4"), ""); // hardware breakpoint unsupported
    assert_eq!(client.command("Z0,80000000,1"), ""); // unsupported kind
    assert_eq!(client.command("Zbogus"), "E01");
    assert_eq!(client.command("c"), "T05thread:1;swbreak:;");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_000c);
    assert_eq!(
        reg_from_g(&g, 6),
        0,
        "breakpoint must stop before executing"
    );
    assert_eq!(client.command("m8000000c,4"), "37530000");
    assert_eq!(client.command("z0,8000000c,4"), "OK");

    // Single-step executes exactly one instruction with a TRAP stop reply.
    assert_eq!(client.command("s"), "T05thread:1;");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0010);
    assert_eq!(reg_from_g(&g, 6), 0x5000);

    // Bad checksum frames are NAKed and never mutate state.
    client.expect_bad_frame(b"$s#00");
    assert_eq!(reg_from_g(&client.command("g"), 32), 0x8000_0010);

    // Continue to guest exit: W00 (and `?` reports the last stop).
    assert_eq!(client.command("c"), "W00");
    assert_eq!(client.command("?"), "W00");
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
    assert_eq!(client.command("qC"), "QC1");
    assert_eq!(client.command("qfThreadInfo"), "m1,2");
    assert_eq!(client.command("qsThreadInfo"), "l");
    assert_eq!(client.command("T2"), "OK");
    assert_eq!(client.command("T3"), "E01");
    assert_eq!(client.command("vCont?"), "vCont;c;C;s;S");
    assert_eq!(client.command("Hg1"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 10), 0, "hart 0 starts with a0 = hartid 0");
    assert_eq!(client.command("Hg2"), "OK");
    assert_eq!(client.command("qC"), "QC2");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 10), 1, "hart 1 starts with a0 = hartid 1");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);
    assert_eq!(client.command("Hg3"), "E01");
    // Hc selection is independent of Hg: clearing Hc must not drop the Hg selection.
    assert_eq!(client.command("Hc1"), "OK");
    assert_eq!(client.command("Hc-1"), "OK");
    assert_eq!(client.command("qC"), "QC2");

    // `s` steps the selected hart, reports its tid, and stops all other harts.
    assert_eq!(client.command("Hg2"), "OK");
    assert_eq!(client.command("s"), "T05thread:2;");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0004);
    assert_eq!(reg_from_g(&g, 10), 5, "addi a0,x0,5 ran on hart 1");
    let extra = decode_hex_text(&client.command("qThreadExtraInfo,2"));
    assert!(
        extra.contains("hart 1") && extra.contains("single-step"),
        "{extra}"
    );
    let extra = decode_hex_text(&client.command("qThreadExtraInfo,1"));
    assert!(
        extra.contains("hart 0") && extra.contains("all-stop"),
        "{extra}"
    );
    assert_eq!(client.command("qThreadExtraInfo,3"), "E01");
    assert_eq!(client.command("Hg1"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000, "hart 0 was not stepped");
    assert_eq!(reg_from_g(&g, 10), 0);
    // `s <addr>` sets the selected hart's pc first, then steps that hart.
    assert_eq!(client.command("s80000000"), "T05thread:1;");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0004);
    assert_eq!(reg_from_g(&g, 10), 5);
    // `vCont` subset: a single hart can be stepped or continued by tid.
    assert_eq!(client.command("vCont;s:2"), "T05thread:2;");
    assert_eq!(client.command("Hg2"), "OK");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0008);
    assert_eq!(reg_from_g(&g, 11), 7, "addi a1,x0,7 ran on hart 1");
    assert_eq!(client.command("vCont;s:3"), ""); // out-of-range tid
    assert_eq!(client.command("vCont;c;s"), ""); // mixed kinds unsupported
    // `vCont;C<sig>:<tid>` continues only the named hart to guest exit.
    assert_eq!(client.command("vCont;C05:1"), "W00");
    assert_eq!(client.command("?"), "W00");
    assert_eq!(client.command("D"), "OK");
    server.finish();

    // Continue a spinning guest, interrupt with Ctrl-C (SIGINT), then kill (k, no reply).
    let server = Server::spawn(&spin, &["--harts", "2", "--port", "0"]);
    let mut client = server.connect();
    assert_eq!(client.command("Z0,80000000,4"), "OK");
    assert_eq!(client.command("c"), "T05thread:1;swbreak:;");
    let extra = decode_hex_text(&client.command("qThreadExtraInfo,1"));
    assert!(
        extra.contains("hart 0") && extra.contains("breakpoint"),
        "{extra}"
    );
    let extra = decode_hex_text(&client.command("qThreadExtraInfo,2"));
    assert!(
        extra.contains("hart 1") && extra.contains("all-stop"),
        "{extra}"
    );
    assert_eq!(client.command("z0,80000000,4"), "OK");
    client.start_command("c");
    client.stream.write_all(&[0x03]).unwrap();
    assert_eq!(client.read_frame(), "T02thread:1;");
    let g = client.command("g");
    assert_eq!(reg_from_g(&g, 32), 0x8000_0000);
    client.stream.write_all(&frame("k")).unwrap();
    client.expect_eof();
    server.finish();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn gdb_trap_stops_map_signals_and_expose_csr_reasons() {
    let dir = tmp_dir("trap");
    let elf = dir.join("trap.elf");
    fs::write(&elf, trap_elf()).unwrap();
    let server = Server::spawn(&elf, &["--port", "0"]);
    let mut client = server.connect();

    // A retired single-step is SIGTRAP, not confused with a trap.
    assert_eq!(client.command("s"), "T05thread:1;");
    assert_eq!(client.command("p20"), hex_le64(0x8000_0004));

    // Continuing into the illegal instruction stops the machine with SIGILL and the
    // trap CSRs selectable by the stop reason.
    assert_eq!(client.command("c"), "T04thread:1;");
    assert_eq!(client.command("p20"), hex_le64(0x8000_0010), "pc = mtvec");
    assert_eq!(client.command("p38"), hex_le64(0x8000_000c), "mepc");
    assert_eq!(
        client.command("p39"),
        hex_le64(2),
        "mcause = illegal instruction"
    );
    assert_eq!(client.command("p3a"), hex_le64(0), "mtval");
    let extra = decode_hex_text(&client.command("qThreadExtraInfo,1"));
    assert!(
        extra.contains("trap cause=0x2 epc=0x8000000c tval=0x0 delegated=false"),
        "{extra}"
    );
    assert_eq!(client.command(&qrcmd("nope")), "E01");

    // With trap stops disabled the guest resumes and handles the trap itself (exits W00).
    assert_eq!(client.command(&qrcmd("traps off")), "OK");
    assert_eq!(client.command("c"), "W00");
    assert_eq!(client.command("?"), "W00");
    assert_eq!(client.command(&qrcmd("traps on")), "OK");
    assert_eq!(client.command("D"), "OK");
    server.finish();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn gdb_virtual_memory_reads_and_mmio_peeks_do_not_mutate_guest() {
    let dir = tmp_dir("virt");
    let elf = dir.join("probe.elf");
    fs::write(&elf, probe_elf()).unwrap();
    let server = Server::spawn(&elf, &["--port", "0"]);
    let mut client = server.connect();

    // Build an Sv39 map (root 0x80010000) with three-level walks:
    // VA 0x80000000 -> PA 0x80000000 (root[2] -> 0x80011000 -> 0x80014000)
    // VA 0x40000000 -> PA 0x80000000 (root[1] -> 0x80012000 -> 0x80015000)
    // Leaf PTEs carry V|R|W and deliberately no A/D bits.
    assert_eq!(client.command("M80010008,8:0148002000000000"), "OK"); // root[1]
    assert_eq!(client.command("M80010010,8:0144002000000000"), "OK"); // root[2]
    assert_eq!(client.command("M80011000,8:0150002000000000"), "OK"); // L1[0]
    assert_eq!(client.command("M80012000,8:0154002000000000"), "OK"); // L1[0]
    assert_eq!(client.command("M80014000,8:0700002000000000"), "OK"); // L0[0]
    assert_eq!(client.command("M80015000,8:0700002000000000"), "OK"); // L0[0]
    // Permit S-mode (PMP entry 0 NAPOT covers all physical memory).
    assert_eq!(
        client.command(&format!("P3e={}", hex_le64(0x003f_ffff_ffff_ffff))),
        "OK"
    );
    assert_eq!(client.command(&format!("P3c={}", hex_le64(0x1f))), "OK");
    // MPRV=1 with MPP=S makes the debugger's data walk use S privilege + satp.
    let mstatus = u64_from_hex_le(&client.command("p2e"));
    assert_eq!(
        client.command(&format!("P2e={}", hex_le64(mstatus | 0x20800))),
        "OK"
    );
    assert_eq!(u64_from_hex_le(&client.command("p2e")) & 0x20800, 0x20800);
    let satp = (8u64 << 60) | 0x80010;
    assert_eq!(client.command(&format!("P2d={}", hex_le64(satp))), "OK");
    assert_eq!(client.command("p2d"), hex_le64(satp));

    // Virtual reads follow the map (the alias page returns the program bytes).
    assert_eq!(client.command("m40000000,4"), "13055000");
    assert_eq!(client.command("m80000000,4"), "13055000");
    assert_eq!(client.command("m40001000,4"), "E14"); // unmapped VA page
    // Virtual stores only ever hit RAM after translation.
    assert_eq!(client.command("M40000100,4:deadbeef"), "OK");
    assert_eq!(client.command("m40000100,4"), "deadbeef");
    assert_eq!(client.command("M40002000,4:deadbeef"), "E14");

    // Physical mode shows the store at PA 0x80000100 and ignores the alias; the walk
    // must not have written A or D bits into either leaf PTE.
    assert_eq!(client.command(&qrcmd("phys")), "OK");
    assert_eq!(client.command("m80000100,4"), "deadbeef");
    assert_eq!(client.command("m40000000,4"), "E14");
    assert_eq!(
        client.command("m80014000,8"),
        hex_le64(0x2000_0007),
        "debug translate must not write A/D bits"
    );
    assert_eq!(client.command("m80015000,8"), hex_le64(0x2000_0007));
    // Safe MMIO peeks: UART LSR readable, test-exit and unsafe windows fail closed.
    assert_eq!(client.command("m10000005,1"), "60");
    assert_eq!(client.command("m00100000,4"), "E14");
    assert_eq!(client.command(&qrcmd("virt")), "OK");
    assert_eq!(client.command("m40000100,4"), "deadbeef");
    assert_eq!(client.command(&qrcmd("bogus")), "E01");
    assert_eq!(client.command("D"), "OK");
    server.finish();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn gdb_checkpoint_out_and_in_reproduce_breakpoint_stop() {
    let dir = tmp_dir("ckpt");
    let elf = dir.join("probe.elf");
    let other = dir.join("other.elf");
    let ckpt1 = dir.join("bkpt1.ckpt");
    let ckpt2 = dir.join("bkpt2.ckpt");
    fs::write(&elf, probe_elf()).unwrap();
    fs::write(&other, spin_elf()).unwrap();

    // Session 1: run to a breakpoint at 0x8000000c, detach and save the stopped state.
    let server = Server::spawn(&elf, &["--port", "0", "--checkpoint-out", path_str(&ckpt1)]);
    let mut client = server.connect();
    assert_eq!(client.command("Z0,8000000c,4"), "OK");
    assert_eq!(client.command("c"), "T05thread:1;swbreak:;");
    assert_eq!(client.command("p20"), hex_le64(0x8000_000c));
    assert_eq!(client.command("D"), "OK");
    let stderr = server.finish();
    assert!(
        stderr.contains("gdb checkpoint saved:") && stderr.contains("at step 3"),
        "unexpected stderr: {stderr}"
    );
    let saved = fs::read(&ckpt1).expect("checkpoint file must exist after detach");
    assert!(saved.starts_with(b"SIMIRCHK"), "checkpoint magic missing");

    // Session 2: restore the snapshot; the pc and registers match the stop and the
    // guest continues from there (a0=5, a1=7 at 0x8000000c, then t1 changes at 0x80000010).
    let server = Server::spawn(
        &elf,
        &[
            "--port",
            "0",
            "--checkpoint-in",
            path_str(&ckpt1),
            "--checkpoint-out",
            path_str(&ckpt2),
        ],
    );
    let mut client = server.connect();
    assert_eq!(client.command("p20"), hex_le64(0x8000_000c));
    assert_eq!(client.command("p0a"), hex_le64(5));
    assert_eq!(client.command("p0b"), hex_le64(7));
    assert_eq!(client.command("s"), "T05thread:1;");
    assert_eq!(client.command("p20"), hex_le64(0x8000_0010));
    assert_eq!(client.command("p06"), hex_le64(0x5000));
    assert_eq!(client.command("D"), "OK");
    let stderr = server.finish();
    assert!(
        stderr.contains("gdb checkpoint saved:") && stderr.contains("at step 4"),
        "unexpected stderr: {stderr}"
    );
    assert!(ckpt2.exists(), "second checkpoint file must exist");

    // Session 3: the same snapshot is reusable for a fresh debugger session.
    let server = Server::spawn(&elf, &["--port", "0", "--checkpoint-in", path_str(&ckpt1)]);
    let mut client = server.connect();
    assert_eq!(client.command("p20"), hex_le64(0x8000_000c));
    assert_eq!(client.command("p0a"), hex_le64(5));
    client.stream.write_all(&frame("k")).unwrap();
    client.expect_eof();
    drop(client);
    server.finish();

    // A checkpoint bound to another ELF (or a missing file) fails closed before binding.
    let output = Command::new(env!("CARGO_BIN_EXE_simctl"))
        .args([
            "debug",
            "gdb",
            path_str(&other),
            "--port",
            "0",
            "--checkpoint-in",
            path_str(&ckpt1),
        ])
        .output()
        .expect("spawn simctl debug gdb");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot restore"), "{stderr}");
    assert!(stderr.contains("image mismatch"), "{stderr}");

    let output = Command::new(env!("CARGO_BIN_EXE_simctl"))
        .args([
            "debug",
            "gdb",
            path_str(&elf),
            "--port",
            "0",
            "--checkpoint-in",
            path_str(&dir.join("missing.ckpt")),
        ])
        .output()
        .expect("spawn simctl debug gdb");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read"), "{stderr}");
    fs::remove_dir_all(&dir).unwrap();
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 temp path")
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
