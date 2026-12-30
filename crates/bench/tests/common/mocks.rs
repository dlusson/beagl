//! Mock engine templates for the bounded-UCI integration tests.
//!
//! One parameterized python mock covers handshake/search/quit behaviors
//! via `__BEHAVIORS__` and per-position bestmoves via `__RESPONSES__`.
//! Placeholders: `__PIDFILE__`, `__LOGFILE__`, `__RESPONSES__`,
//! `__BEHAVIORS__`.
//!
//! BEHAVIORS keys: "uci", "isready", "quit", "*" (after handshake).
//! Directives: hang, eof, partial, whitespace, near-miss, crlf, overlong,
//! trickle, ignore, exit42, fork-hold, stop-reading.
//! RESPONSES maps the position "moves" key to a bestmove token, or a
//! directive: HANG, EOF, TRICKLE, NULL, OVERLONG, RAW:<line>, NPS-EOF
//! (info nps line, then deterministic stdin+stdout close and exit),
//! NPS-HANG (info nps line then hang).

pub const MOCK_ENGINE: &str = r#"#!/usr/bin/env python3
import os, sys, time

PIDFILE = "__PIDFILE__"
LOGFILE = "__LOGFILE__"
RESPONSES = __RESPONSES__
BEHAVIORS = __BEHAVIORS__

def log(cmd):
    if LOGFILE:
        with open(LOGFILE, "a") as handle:
            handle.write(cmd + "\n")

with open(PIDFILE + "." + str(os.getpid()), "w") as handle:
    handle.write(str(os.getpid()))

def directive(name):
    return BEHAVIORS.get(name, "")

def deterministic_eof_exit():
    # Parent early review 2, blocker C: close STDIN first, then STDOUT,
    # then exit without interpreter teardown. The client can only observe
    # the stdout EOF after stdin is already closed, so a later quit write
    # deterministically fails with EPIPE instead of racing interpreter
    # shutdown (sys.exit teardown can leave stdin briefly writable).
    os.close(0)
    os.close(1)
    os._exit(0)

def emit(text, behavior):
    if behavior == "trickle":
        for ch in text:
            print(ch, end="", flush=True)
            time.sleep(0.005)
    elif behavior == "crlf":
        sys.stdout.write(text.replace("\n", "\r\n") + "\r\n")
        sys.stdout.flush()
    else:
        print(text, flush=True)

position = ""
handshake_done = False
for raw in sys.stdin:
    cmd = raw.strip()
    log(cmd)
    if cmd == "uci":
        behavior = directive("uci")
        if behavior == "hang":
            time.sleep(30)
        elif behavior == "eof":
            deterministic_eof_exit()
        elif behavior == "partial":
            print("uci", flush=True)
            time.sleep(30)
        elif behavior == "overlong":
            print("x" * 9000, flush=True)
        else:
            emit("id name MockBounded\nuciok", behavior)
            handshake_done = True
            if directive("*") == "stop-reading":
                time.sleep(30)
    elif cmd == "isready":
        behavior = directive("isready")
        if behavior == "hang":
            time.sleep(30)
        elif behavior == "eof":
            deterministic_eof_exit()
        elif behavior == "partial":
            print("readyo", flush=True)
            time.sleep(30)
        elif behavior == "whitespace":
            print("readyok ", flush=True)
        elif behavior == "near-miss":
            print("readyokay", flush=True)
        else:
            emit("readyok", behavior)
    elif cmd.startswith("position "):
        position = cmd
    elif cmd.startswith("go "):
        key = position.split(" moves ", 1)[1] if " moves " in position else ""
        resp = RESPONSES.get(key, RESPONSES.get("*", "a1a1"))
        if resp == "HANG":
            time.sleep(30)
        elif resp == "EOF":
            deterministic_eof_exit()
        elif resp == "TRICKLE":
            emit("info depth 1 nps 500\nbestmove e2e4\n", "trickle")
        elif resp == "NPS-EOF":
            print("info depth 1 nps 777", flush=True)
            deterministic_eof_exit()
        elif resp == "NPS-HANG":
            print("info depth 1 nps 777", flush=True)
            time.sleep(30)
        elif resp == "NULL":
            print("bestmove", flush=True)
        elif resp == "OVERLONG":
            print("x" * 9000, flush=True)
        elif resp.startswith("RAW:"):
            print(resp[4:], flush=True)
        else:
            print("info depth 1 nps 1000 pv " + resp, flush=True)
            print("bestmove " + resp, flush=True)
    elif cmd == "quit":
        behavior = directive("quit")
        if behavior == "ignore":
            pass
        elif behavior == "exit42":
            sys.exit(42)
        elif behavior == "fork-hold":
            pid = os.fork()
            if pid == 0:
                time.sleep(2)
                os._exit(0)
            with open(PIDFILE + ".holder", "w") as handle:
                handle.write(str(pid))
            sys.exit(0)
        else:
            sys.exit(0)
"#;
