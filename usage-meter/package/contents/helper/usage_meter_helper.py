#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Usage Meter helper: collects AI-tool token usage, system and GPU metrics.

Standard library only. Read-only. Opens no socket and no port.

Modes
  (default)   print one JSON object per line on stdout every --fast seconds
  --once      print one JSON object and exit
  --daemon    write the JSON object atomically to
              $XDG_RUNTIME_DIR/usage-meter/state.json (dir 0700, file 0600)

Every metric is an object {"v": value, "ok": bool, "src": source[, "why": text]}.
A metric with ok=false has v=null; nothing is ever estimated or invented.

Privacy: from AI tool logs only token counts, model ids, session ids and
timestamps are extracted. Message content, credentials and command lines are
never stored, printed or logged.
"""

import argparse
import datetime
import fcntl
import glob
import json
import os
import re
import signal
import select
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request

VERSION = "1.0"
HOME = os.path.expanduser("~")
STATE_OWNED = None     # state file to remove on exit, once this process holds the lock
WEEK = 7 * 86400
FIVE_H = 5 * 3600


def ok(value, src):
    return {"v": value, "ok": True, "src": src}


def bad(src, why):
    return {"v": None, "ok": False, "src": src, "why": why}


def read_text(path):
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        return f.read()


def read_int(path):
    return int(read_text(path).strip())


def metric_int(path, scale=1.0, digits=None):
    """Read one integer sysfs/procfs file into a metric."""
    try:
        value = read_int(path) * scale
        if digits is not None:
            value = round(value, digits)
        elif scale == 1.0:
            value = int(value)
        return ok(value, path)
    except OSError as e:
        return bad(path, e.strerror or str(e))
    except ValueError:
        return bad(path, "unreadable value")


# --------------------------------------------------------------------------
# System
# --------------------------------------------------------------------------

class System:
    def __init__(self):
        self.prev_cpu = None
        self.prev_net = None
        self.cpu_temp_path = self._find_cpu_temp()
        self.disk = None

    @staticmethod
    def _find_cpu_temp():
        """Locate the CPU temperature sensor by hwmon name and label."""
        wanted = (("k10temp", ("Tctl", "Tdie")), ("zenpower", ("Tctl", "Tdie")),
                  ("coretemp", ("Package id 0",)))
        for driver, labels in wanted:
            for hw in sorted(glob.glob("/sys/class/hwmon/hwmon*")):
                try:
                    if read_text(hw + "/name").strip() != driver:
                        continue
                except OSError:
                    continue
                found = {}
                for lab in glob.glob(hw + "/temp*_label"):
                    try:
                        found[read_text(lab).strip()] = lab[:-len("_label")] + "_input"
                    except OSError:
                        pass
                for label in labels:
                    if label in found:
                        return (found[label], driver + " " + label)
        return None

    def cpu(self):
        src = "/proc/stat"
        try:
            rows = {}
            for line in read_text(src).splitlines():
                if not line.startswith("cpu"):
                    break
                parts = line.split()
                vals = [int(x) for x in parts[1:9]]
                idle = vals[3] + vals[4]
                rows[parts[0]] = (sum(vals), idle)
        except (OSError, ValueError) as e:
            self.prev_cpu = None
            return {"total": bad(src, str(e)), "cores": bad(src, str(e))}
        prev, self.prev_cpu = self.prev_cpu, rows
        if not prev:
            why = "needs two samples"
            return {"total": bad(src, why), "cores": bad(src, why)}

        def pct(name):
            total = rows[name][0] - prev[name][0]
            idle = rows[name][1] - prev[name][1]
            return round(100.0 * (total - idle) / total, 1) if total > 0 else 0.0

        cores = [pct(n) for n in sorted((k for k in rows if k != "cpu" and k in prev),
                                        key=lambda k: int(k[3:]))]
        return {"total": ok(pct("cpu"), src), "cores": ok(cores, src)}

    @staticmethod
    def memory():
        src = "/proc/meminfo"
        try:
            info = {}
            for line in read_text(src).splitlines():
                key, _, rest = line.partition(":")
                info[key] = int(rest.split()[0]) * 1024
            total, avail = info["MemTotal"], info["MemAvailable"]
            out = {"ram_total": ok(total, src), "ram_used": ok(total - avail, src + " (MemTotal-MemAvailable)")}
            st, sf = info.get("SwapTotal", 0), info.get("SwapFree", 0)
            out["swap_total"] = ok(st, src)
            out["swap_used"] = ok(st - sf, src + " (SwapTotal-SwapFree)")
            return out
        except (OSError, ValueError, KeyError, IndexError) as e:
            return {k: bad(src, str(e)) for k in ("ram_total", "ram_used", "swap_total", "swap_used")}

    @staticmethod
    def load():
        src = "/proc/loadavg"
        try:
            return ok([float(x) for x in read_text(src).split()[:3]], src)
        except (OSError, ValueError) as e:
            return bad(src, str(e))

    def temperature(self):
        if not self.cpu_temp_path:
            return bad("/sys/class/hwmon", "no k10temp/zenpower/coretemp sensor found")
        path, label = self.cpu_temp_path
        m = metric_int(path, 0.001, 1)
        m["label"] = label
        return m

    def network(self):
        src = "/sys/class/net/*/statistics"
        now = time.monotonic()
        cur = {}
        try:
            for name in sorted(os.listdir("/sys/class/net")):
                base = "/sys/class/net/" + name
                if name == "lo":
                    continue
                try:
                    if read_text(base + "/operstate").strip() == "down":
                        continue
                    cur[name] = (read_int(base + "/statistics/rx_bytes"),
                                 read_int(base + "/statistics/tx_bytes"))
                except (OSError, ValueError):
                    continue
        except OSError as e:
            return {"rx_rate": bad(src, str(e)), "tx_rate": bad(src, str(e)), "ifaces": bad(src, str(e))}
        prev, self.prev_net = self.prev_net, (now, cur)
        if not cur:
            why = "no active network interface"
            return {"rx_rate": bad(src, why), "tx_rate": bad(src, why), "ifaces": ok([], src)}
        if not prev or now <= prev[0]:
            why = "needs two samples"
            return {"rx_rate": bad(src, why), "tx_rate": bad(src, why), "ifaces": ok(sorted(cur), src)}
        dt = now - prev[0]
        rx = tx = 0
        for name, (r, t) in cur.items():
            if name in prev[1]:
                rx += max(0, r - prev[1][name][0])
                tx += max(0, t - prev[1][name][1])
        return {"rx_rate": ok(round(rx / dt), src), "tx_rate": ok(round(tx / dt), src),
                "ifaces": ok(sorted(cur), src)}

    def disks(self, refresh):
        if self.disk is not None and not refresh:
            return self.disk
        out = []
        seen_dev = {}
        for mount in ("/", "/home"):
            src = "statvfs(%s)" % mount
            try:
                st = os.statvfs(mount)
                total = st.f_blocks * st.f_frsize
                entry = {"mount": mount, "ok": True, "src": src, "total": total,
                         "used": (st.f_blocks - st.f_bfree) * st.f_frsize,
                         "avail": st.f_bavail * st.f_frsize,
                         "same_as": None}
                # Subvolumes of one btrfs filesystem report identical block counts.
                key = (st.f_blocks, st.f_bfree, st.f_frsize)
                if key in seen_dev:
                    entry["same_as"] = seen_dev[key]
                else:
                    seen_dev[key] = mount
                out.append(entry)
            except OSError as e:
                out.append({"mount": mount, "ok": False, "src": src, "why": e.strerror or str(e)})
        self.disk = out
        return out

    def collect(self, slow):
        data = {"cpu": self.cpu(), "load": self.load(), "cpu_temp": self.temperature(),
                "net": self.network(), "disks": self.disks(slow)}
        data.update(self.memory())
        return data


# --------------------------------------------------------------------------
# GPU (amdgpu)
# --------------------------------------------------------------------------

def _to_bytes(text):
    """Parse an fdinfo memory value such as '657876 KiB'."""
    parts = text.split()
    if not parts:
        return 0
    value = int(parts[0])
    unit = parts[1] if len(parts) > 1 else ""
    return value * {"KiB": 1024, "MiB": 1024 ** 2, "GiB": 1024 ** 3}.get(unit, 1)


class Gpu:
    def __init__(self):
        self.card = None        # /sys/class/drm/cardN
        self.info = {}
        self.hwmon = None
        self.why = "not probed"
        self.prev_engine = None  # (monotonic, {client_id: ns})
        self.apps = bad("/proc/*/fdinfo", "not sampled yet")
        self.uid = os.getuid()
        self.no_drm = {}         # pid -> scans to skip; processes seen without a DRM fd
        self.drm_fds = {}        # pid -> [scans until the fd list is re-read, [fd, ...]]
        self.probe()

    def probe(self):
        """Pick the discrete AMD card: amdgpu driver, largest dedicated VRAM."""
        best = None
        others = []
        for card in sorted(glob.glob("/sys/class/drm/card*")):
            if not re.fullmatch(r"card\d+", os.path.basename(card)):
                continue
            dev = card + "/device"
            try:
                driver = os.path.basename(os.readlink(dev + "/driver"))
                vendor = read_text(dev + "/vendor").strip()
            except OSError:
                continue
            if driver != "amdgpu" or vendor != "0x1002":
                others.append("%s (%s)" % (os.path.basename(card), driver))
                continue
            try:
                vram = read_int(dev + "/mem_info_vram_total")
            except (OSError, ValueError):
                vram = 0
            if best is None or vram > best[0]:
                best = (vram, card)
        if best is None:
            self.card = None
            self.why = "no amdgpu device under /sys/class/drm" + (
                " (found: %s)" % ", ".join(others) if others else "")
            return
        self.card = best[1]
        dev = self.card + "/device"
        slot = os.path.basename(os.path.realpath(dev))
        try:
            pci_id = "%s:%s" % (read_text(dev + "/vendor").strip()[2:], read_text(dev + "/device").strip()[2:])
        except OSError:
            pci_id = "unknown"
        self.info = {"card": os.path.basename(self.card), "slot": slot, "pci_id": pci_id,
                     "name": self._pci_name(pci_id),
                     "driver": "amdgpu", "selected_by": "largest mem_info_vram_total among amdgpu devices"}
        self.hwmon = None
        for hw in sorted(glob.glob(dev + "/hwmon/hwmon*")):
            self.hwmon = hw
            break

    @staticmethod
    def _pci_name(pci_id):
        """Device name from the hwdata PCI database, or None."""
        vendor, _, device = pci_id.partition(":")
        for db in ("/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"):
            try:
                in_vendor = False
                with open(db, "r", encoding="utf-8", errors="replace") as f:
                    for line in f:
                        if line.startswith(vendor + "  "):
                            in_vendor = True
                        elif in_vendor and line.startswith("\t" + device + "  "):
                            return line.split("  ", 1)[1].strip()
                        elif in_vendor and line[:1] not in ("\t", "#", "\n"):
                            return None
            except OSError:
                continue
        return None

    def _labelled(self, prefix):
        """Map hwmon labels (edge, junction, sclk, ...) to their input files."""
        found = {}
        if not self.hwmon:
            return found
        for lab in glob.glob("%s/%s*_label" % (self.hwmon, prefix)):
            try:
                found[read_text(lab).strip()] = lab[:-len("_label")] + "_input"
            except OSError:
                pass
        return found

    def collect(self, slow):
        if not self.card or not os.path.exists(self.card):
            self.probe()
        if not self.card:
            return {"present": bad("/sys/class/drm", self.why)}
        dev = self.card + "/device"
        out = {"present": ok(True, self.card), "info": self.info}
        out["busy"] = metric_int(dev + "/gpu_busy_percent")
        out["mem_busy"] = metric_int(dev + "/mem_busy_percent")
        for key in ("vram_used", "vram_total", "gtt_used", "gtt_total"):
            out[key] = metric_int("%s/mem_info_%s" % (dev, key))

        no_hwmon = "no hwmon directory under the GPU device"
        hw = self.hwmon
        load_source = "GPU busy × (power draw / power cap), like nvtop"
        out["effective_load"] = bad(load_source, no_hwmon)
        if hw:
            power = metric_int(hw + "/power1_average")
            if not power["ok"]:
                power = metric_int(hw + "/power1_input")
            out["power"] = ok(round(power["v"] * 1e-6, 1), power["src"]) if power["ok"] else power
            cap = metric_int(hw + "/power1_cap")
            if not cap["ok"] or cap["v"] <= 0:
                cap = metric_int(hw + "/power1_cap_default")
            if not out["busy"]["ok"]:
                out["effective_load"] = bad(load_source, "GPU busy reading unavailable")
            elif not power["ok"] or power["v"] < 0:
                out["effective_load"] = bad(load_source, "GPU power reading unavailable")
            elif not cap["ok"] or cap["v"] <= 0:
                out["effective_load"] = bad(load_source, "no positive GPU power cap")
            else:
                effective = out["busy"]["v"] * power["v"] // cap["v"]
                out["effective_load"] = ok(max(0, min(100, effective)), load_source)
            temps = self._labelled("temp")
            for label in ("edge", "junction", "mem"):
                out["temp_" + label] = (metric_int(temps[label], 0.001, 1) if label in temps
                                        else bad(hw + "/temp*_label", "no '%s' sensor" % label))
            freqs = self._labelled("freq")
            for label in ("sclk", "mclk"):
                out[label] = (metric_int(freqs[label], 1e-6, 0) if label in freqs
                              else bad(hw + "/freq*_label", "no '%s' clock" % label))
            out["fan_rpm"] = (metric_int(hw + "/fan1_input") if os.path.exists(hw + "/fan1_input")
                              else bad(hw + "/fan1_input", "no fan sensor"))
            volts = self._labelled("in")
            out["vddgfx"] = (metric_int(volts["vddgfx"], 0.001, 3) if "vddgfx" in volts
                             else bad(hw + "/in*_label", "no vddgfx sensor"))
        else:
            for key in ("power", "temp_edge", "temp_junction", "temp_mem", "sclk", "mclk", "fan_rpm", "vddgfx"):
                out[key] = bad(dev + "/hwmon", no_hwmon)
        if slow:
            self.apps = self.scan_apps()
        out["apps"] = self.apps
        return out

    def scan_apps(self):
        """Per-process VRAM from DRM fdinfo, own processes only, deduplicated by drm-client-id."""
        src = "/proc/<pid>/fdinfo (drm-memory-vram, drm-engine-gfx; own processes)"
        slot = self.info.get("slot")
        me = os.getpid()
        clients = {}   # client id -> (pid, vram, gtt, engine_ns)
        try:
            pids = [p for p in os.listdir("/proc") if p.isdigit()]
        except OSError as e:
            return bad(src, str(e))
        # Most processes never open the GPU. One seen without a DRM fd is
        # looked at again only every 6th scan, which keeps the scan cheap.
        skip = self.no_drm
        self.no_drm = {}
        for pid in pids:
            if int(pid) == me:
                continue
            wait = skip.get(pid, 0)
            if wait > 0:
                self.no_drm[pid] = wait - 1
                continue
            base = "/proc/" + pid
            cached = self.drm_fds.get(pid)
            if cached and cached[0] > 0:
                cached[0] -= 1
                texts = []
                for fd in cached[1]:
                    try:
                        texts.append(read_text("%s/fdinfo/%s" % (base, fd)))
                    except OSError:
                        cached[0] = 0   # fd closed or process gone: re-list next scan
            else:
                try:
                    if os.stat(base).st_uid != self.uid:
                        self.no_drm[pid] = 5
                        continue
                    fds = os.listdir(base + "/fd")
                except OSError:
                    self.drm_fds.pop(pid, None)
                    continue
                texts = []
                drm = []
                for fd in fds:
                    try:
                        if not os.readlink("%s/fd/%s" % (base, fd)).startswith("/dev/dri/"):
                            continue
                        drm.append(fd)
                        texts.append(read_text("%s/fdinfo/%s" % (base, fd)))
                    except OSError:
                        continue
                if not drm:
                    self.no_drm[pid] = 5
                    self.drm_fds.pop(pid, None)
                    continue
                self.drm_fds[pid] = [5, drm]
            for text in texts:
                fields = {}
                for line in text.splitlines():
                    if line.startswith(("drm-", "amd-")):
                        key, _, val = line.partition(":")
                        fields[key] = val.strip()
                cid = fields.get("drm-client-id")
                if cid is None or fields.get("drm-pdev") != slot or cid in clients:
                    continue
                try:
                    vram = _to_bytes(fields.get("drm-memory-vram") or fields.get("drm-resident-vram") or "0")
                    gtt = _to_bytes(fields.get("drm-memory-gtt") or fields.get("drm-resident-gtt") or "0")
                    engine = int((fields.get("drm-engine-gfx") or "0").split()[0])
                except (ValueError, IndexError):
                    continue
                clients[cid] = (pid, vram, gtt, engine)
        alive = set(pids)
        for pid in [p for p in self.drm_fds if p not in alive]:
            del self.drm_fds[pid]

        now = time.monotonic()
        prev, self.prev_engine = self.prev_engine, (now, {c: v[3] for c, v in clients.items()})
        per_pid = {}
        for cid, (pid, vram, gtt, engine) in clients.items():
            entry = per_pid.setdefault(pid, {"vram": 0, "gtt": 0, "ns": 0, "have_prev": False})
            entry["vram"] += vram
            entry["gtt"] += gtt
            if prev and cid in prev[1]:
                entry["ns"] += max(0, engine - prev[1][cid])
                entry["have_prev"] = True
        dt = (now - prev[0]) if prev else 0
        by_name = {}
        for pid, entry in per_pid.items():
            try:
                name = read_text("/proc/%s/comm" % pid).strip()
            except OSError:
                continue
            agg = by_name.setdefault(name, {"name": name, "vram": 0, "gtt": 0, "procs": 0, "gfx": None})
            agg["vram"] += entry["vram"]
            agg["gtt"] += entry["gtt"]
            agg["procs"] += 1
            if entry["have_prev"] and dt > 0:
                agg["gfx"] = round((agg["gfx"] or 0) + 100.0 * entry["ns"] / (dt * 1e9), 1)
        ranked = sorted(by_name.values(), key=lambda a: a["vram"], reverse=True)
        result = ok(ranked[:5], src)
        result["clients"] = len(clients)
        result["apps_total"] = len(ranked)
        result["vram_sum"] = sum(a["vram"] for a in ranked)
        return result


# --------------------------------------------------------------------------
# AI usage
# --------------------------------------------------------------------------
# A record is (ts_seconds, model, input, output, reasoning, cache_read,
# cache_write, session_id, via). "output" always includes reasoning tokens.

class ClaudeCode:
    """Claude Code transcripts: ~/.claude/projects/**/*.jsonl (assistant lines with message.usage)."""
    name = "Claude Code"
    key = "claude"

    def __init__(self):
        self.root = os.path.join(os.environ.get("CLAUDE_CONFIG_DIR", os.path.join(HOME, ".claude")), "projects")
        self.files = {}     # path -> [inode, offset]
        self.records = {}   # (message id, request id) -> record
        self.src = self.root + "/**/*.jsonl"
        self.fields = "input, output (includes thinking), thinking, cache read, cache write, model, timestamp"

    def update(self, now):
        if not os.path.isdir(self.root):
            return "directory not found: " + self.root
        cutoff = now - WEEK
        alive = set()
        for path in glob.iglob(os.path.join(self.root, "**", "*.jsonl"), recursive=True):
            try:
                st = os.stat(path)
            except OSError:
                continue
            if st.st_mtime < cutoff:
                continue
            alive.add(path)
            state = self.files.get(path)
            if state is None or state[0] != st.st_ino or st.st_size < state[1]:
                state = self.files[path] = [st.st_ino, 0]
            if st.st_size > state[1]:
                self._read(path, state, cutoff)
        for path in list(self.files):
            if path not in alive:
                del self.files[path]
        for key in [k for k, r in self.records.items() if r[0] < cutoff]:
            del self.records[key]
        return None

    def _read(self, path, state, cutoff):
        try:
            with open(path, "rb") as f:
                f.seek(state[1])
                chunk = f.read()
        except OSError:
            return
        end = chunk.rfind(b"\n")
        if end < 0:
            return
        state[1] += end + 1
        for line in chunk[:end].split(b"\n"):
            if b'"usage"' not in line or b'"assistant"' not in line:
                continue
            try:
                obj = json.loads(line)
                msg = obj.get("message")
                if obj.get("type") != "assistant" or not isinstance(msg, dict):
                    continue
                usage = msg.get("usage")
                model = msg.get("model")
                if not isinstance(usage, dict) or not model or model == "<synthetic>":
                    continue
                ts = datetime.datetime.fromisoformat(obj["timestamp"].replace("Z", "+00:00")).timestamp()
                if ts < cutoff:
                    continue
                details = usage.get("output_tokens_details") or {}
                key = (msg.get("id") or obj.get("uuid"), obj.get("requestId"))
                # A response is logged once per content block with the same
                # usage; the last line for a message id wins.
                self.records[key] = (
                    ts, str(model),
                    int(usage.get("input_tokens") or 0),
                    int(usage.get("output_tokens") or 0),
                    int(details.get("thinking_tokens") or 0),
                    int(usage.get("cache_read_input_tokens") or 0),
                    int(usage.get("cache_creation_input_tokens") or 0),
                    str(obj.get("sessionId") or ""),
                    str(obj.get("entrypoint") or ""))
            except (ValueError, KeyError, TypeError, AttributeError):
                continue
            finally:
                obj = msg = None

    def all(self):
        return self.records.values()


class OpenCode:
    """OpenCode SQLite store: session_message rows of type 'assistant' (token fields only)."""
    name = "OpenCode"
    key = "opencode"
    QUERY = (
        "SELECT id, session_id, time_created, time_updated,"
        " json_extract(data,'$.model.providerID'), json_extract(data,'$.model.id'),"
        " json_extract(data,'$.tokens.input'), json_extract(data,'$.tokens.output'),"
        " json_extract(data,'$.tokens.reasoning'), json_extract(data,'$.tokens.cache.read'),"
        " json_extract(data,'$.tokens.cache.write'), json_extract(data,'$.error.type')"
        " FROM session_message WHERE type='assistant' AND time_created > ? AND time_updated > ?")

    def __init__(self):
        data_home = os.environ.get("XDG_DATA_HOME", os.path.join(HOME, ".local", "share"))
        self.db = os.path.join(data_home, "opencode", "opencode.db")
        self.src = self.db + " (session_message, read-only)"
        self.fields = "input, output, reasoning, cache read, cache write, provider/model, timestamp"
        self.records = {}
        self.updated = {}
        self.high_water = 0
        self.stamp = None
        self.chatgpt_limit = 0   # last "usage limit reached" answer from ChatGPT
        self.chatgpt_ok = 0      # last ChatGPT request that completed

    def limit_note(self, now):
        """What OpenCode's own records say about the ChatGPT plan. No percentage exists locally."""
        if not self.chatgpt_limit and not self.chatgpt_ok:
            return None
        blocked = self.chatgpt_limit > self.chatgpt_ok
        return {"key": "chatgpt", "name": "ChatGPT (via OpenCode)", "blocked": blocked,
                "since": self.chatgpt_limit if blocked else self.chatgpt_ok,
                "src": self.src + ", error.type provider.chatgpt-limit",
                "why": "ChatGPT gives OpenCode no remaining percentage or reset time, and refuses its login on "
                       "the usage endpoint. This line reports only whether the last request hit the limit."}

    def update(self, now):
        if not os.path.isfile(self.db):
            return "database not found: " + self.db
        stamp = []
        for suffix in ("", "-wal"):
            try:
                st = os.stat(self.db + suffix)
                stamp.append((st.st_mtime_ns, st.st_size))
            except OSError:
                stamp.append(None)
        cutoff_ms = int((now - WEEK) * 1000)
        if stamp != self.stamp:
            conn = None
            try:
                # mode=ro: SQLite never writes the database or its WAL.
                conn = sqlite3.connect("file:%s?mode=ro" % self.db.replace("?", "%3f").replace("#", "%23"),
                                       uri=True, timeout=1.0)
                conn.execute("PRAGMA query_only=ON")
                rows = conn.execute(self.QUERY, (cutoff_ms, self.high_water - 60000)).fetchall()
            except sqlite3.Error as e:
                return "cannot read database: %s" % e
            finally:
                if conn is not None:
                    conn.close()
            for mid, sid, created, updated, provider, model, tin, tout, treason, cread, cwrite, error in rows:
                self.high_water = max(self.high_water, updated or 0)
                if provider == "openai":
                    if error == "provider.chatgpt-limit":
                        self.chatgpt_limit = max(self.chatgpt_limit, created / 1000.0)
                    elif tout is not None:
                        self.chatgpt_ok = max(self.chatgpt_ok, created / 1000.0)
                if tin is None and tout is None:
                    continue    # response still streaming or aborted: no usage recorded
                reasoning = int(treason or 0)
                self.records[mid] = (
                    created / 1000.0, "%s/%s" % (provider or "?", model or "?"),
                    int(tin or 0), int(tout or 0) + reasoning, reasoning,
                    int(cread or 0), int(cwrite or 0), str(sid), str(provider or ""))
            self.stamp = stamp
        cutoff = now - WEEK
        for key in [k for k, r in self.records.items() if r[0] < cutoff]:
            del self.records[key]
        return None

    def all(self):
        return self.records.values()


class Codex:
    """Codex CLI is detected but not parsed: its log format could not be verified on this machine."""
    name = "Codex CLI"
    key = "codex"

    def __init__(self):
        self.root = os.path.join(os.environ.get("CODEX_HOME", os.path.join(HOME, ".codex")))
        self.src = self.root + "/sessions"
        self.fields = ""

    def update(self, now):
        if not os.path.isdir(self.root):
            return "Codex CLI not installed (%s does not exist)" % self.root
        return "Codex CLI found, but its session-log format is not verified, so it is not counted"

    def all(self):
        return ()


def live_entry(source, now):
    """Last good answer, marked stale when a refresh is overdue. Windows whose
    reset time has passed are dropped: their numbers describe the old window."""
    result = source.result
    if not result:
        return None
    windows = [w for w in result["windows"] if w["resets_at"] is None or w["resets_at"] > now]
    if not windows:
        return None
    stale = now - result["updated"] > 2.5 * source.INTERVAL
    return dict(result, windows=windows, stale=stale, error=source.error if stale else None)


def window_label(minutes):
    """Name a rate-limit window by its real length; never assume which is which."""
    if minutes == 300:
        return "five_hour", "5 h"
    if minutes == 10080:
        return "seven_day", "Week"
    if not minutes:
        return "window", "Limit"
    if minutes % 1440 == 0:
        return "d%d" % (minutes // 1440), "%d d" % (minutes // 1440)
    if minutes % 60 == 0:
        return "h%d" % (minutes // 60), "%d h" % (minutes // 60)
    return "m%d" % minutes, "%d min" % minutes


class InvalidLimit(ValueError):
    """A malformed reading must not authorize work from a partial or cached report."""


def used_percent(window, field):
    value = window.get(field) if isinstance(window, dict) else None
    # JSON booleans are Python ints. Check before conversion, rounding or subtraction.
    if type(value) not in (int, float) or not 0 <= value <= 100:
        raise InvalidLimit("invalid %s: expected a number from 0 to 100" % field)
    return float(value)


class CodexLimits:
    """Opt-in: ChatGPT plan limits through the Codex CLI's documented app server.

    Runs `codex app-server` on its default stdio transport, performs the
    initialize handshake and calls account/rateLimits/read and
    account/usage/read. Codex signs in and talks to OpenAI itself; this helper
    never sees a token. Only read methods are called: nothing here redeems a
    reset, buys credits, signs out or starts a model request.
    """
    INTERVAL = 300
    TIMEOUT = 25

    def __init__(self):
        self.binary = shutil.which("codex")
        self.result = None
        self.error = "not queried yet" if self.binary else "the Codex CLI is not installed"
        self.next = 0
        self.failures = 0
        self.busy = False

    def poll(self, force=False):
        if not self.binary or self.busy:
            return
        now = time.time()
        # A window that has reset must be read again, not assumed to be empty.
        expired = self.result and any(w["resets_at"] and w["resets_at"] <= now for w in self.result["windows"])
        if not (force or expired or time.monotonic() >= self.next):
            return
        self.busy = True
        self.next = time.monotonic() + self.INTERVAL
        threading.Thread(target=self._query, daemon=True).start()

    def _query(self):
        try:
            result, error = self._fetch()
        except InvalidLimit as exc:
            # Unlike a transport outage, a bad report invalidates the last good one.
            self.result = None
            result, error = None, str(exc)
        except Exception as e:
            result, error = None, type(e).__name__
        if result:
            self.result, self.error, self.failures = result, None, 0
        else:
            self.error = error
            self.failures += 1
            # Bounded exponential backoff: 1, 2, 4 ... 60 minutes.
            self.next = time.monotonic() + min(3600, 60 * 2 ** min(self.failures - 1, 6))
        self.busy = False

    def entry(self, now):
        return live_entry(self, now)

    def _fetch(self):
        try:
            proc = subprocess.Popen([self.binary, "app-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, text=True)
        except OSError as e:
            return None, "could not start the Codex CLI (%s)" % (e.strerror or type(e).__name__)
        deadline = time.monotonic() + self.TIMEOUT

        def send(message):
            proc.stdin.write(json.dumps(message) + "\n")
            proc.stdin.flush()

        def answer(request_id):
            while time.monotonic() < deadline:
                ready, _, _ = select.select([proc.stdout], [], [], max(0.0, deadline - time.monotonic()))
                if not ready:
                    break
                line = proc.stdout.readline()
                if not line:
                    break
                try:
                    message = json.loads(line)
                except ValueError:
                    continue
                if isinstance(message, dict) and message.get("id") == request_id:
                    return message
            return None

        try:
            send({"method": "initialize", "id": 0, "params": {"clientInfo": {
                "name": "usage-meter", "title": "Usage Meter", "version": VERSION}}})
            if not answer(0):
                return None, "the Codex app server did not answer the handshake (unsupported version?)"
            send({"method": "initialized"})
            send({"method": "account/read", "id": 1, "params": {"refreshToken": False}})
            account = answer(1)
            if not account or "error" in account:
                return None, "Codex could not read the account"
            if not (account.get("result") or {}).get("account"):
                return None, "Codex is not signed in; run `codex login`"
            send({"method": "account/rateLimits/read", "id": 2})
            limits = answer(2)
            if not limits:
                return None, "no answer from OpenAI in %d s" % self.TIMEOUT
            if "error" in limits:
                return None, "OpenAI refused the rate-limit read: %s" % str((limits["error"] or {}).get("message"))[:120]
            send({"method": "account/usage/read", "id": 3})
            usage = answer(3)
        except (OSError, ValueError) as e:
            return None, "lost the Codex app server (%s)" % type(e).__name__
        finally:
            try:
                proc.stdin.close()
                proc.wait(timeout=5)
            except Exception:
                proc.kill()
        data = limits.get("result")
        if not isinstance(data, dict):
            raise InvalidLimit("invalid Codex rate-limit report")
        buckets = data.get("rateLimitsByLimitId")
        if buckets is None or buckets == {}:
            buckets = {"": data.get("rateLimits")}
        if not isinstance(buckets, dict):
            raise InvalidLimit("invalid Codex rate-limit buckets")
        windows = []
        plan = reached = None
        for limit_id, bucket in buckets.items():
            if not isinstance(bucket, dict):
                raise InvalidLimit("invalid Codex rate-limit bucket")
            plan = plan or bucket.get("planType")
            reached = reached or bucket.get("rateLimitReachedType")
            name = bucket.get("limitName") or (limit_id if len(buckets) > 1 else "")
            for slot in ("primary", "secondary"):
                window = bucket.get(slot)
                if window is None:
                    continue
                used = used_percent(window, "usedPercent")
                key, label = window_label(window.get("windowDurationMins"))
                resets = window.get("resetsAt")
                windows.append({"key": (limit_id + ":" if name else "") + key,
                                "label": ("%s %s" % (name, label)).strip(), "used": round(used, 1),
                                "remaining": round(max(0.0, 100.0 - used), 1),
                                "resets_at": float(resets) if isinstance(resets, (int, float)) else None})
        if not windows:
            raise InvalidLimit("the answer contained no rate-limit window")
        entry = {"key": "codex", "name": "ChatGPT", "updated": time.time(), "windows": windows,
                 "src": "codex app-server, account/rateLimits/read (documented; Codex's own login)",
                 "plan": plan, "reached": reached,
                 "reset_credits": (data.get("rateLimitResetCredits") or {}).get("availableCount")}
        result = (usage or {}).get("result") or {}
        if isinstance(result.get("summary"), dict):
            # Account-wide activity as OpenAI counts it. A different measurement
            # from the local token logs; shown apart and never added to them.
            today = datetime.date.today().isoformat()
            entry["account"] = {
                "lifetime_tokens": result["summary"].get("lifetimeTokens"),
                "today_tokens": next((b.get("tokens") for b in result.get("dailyUsageBuckets") or []
                                      if b.get("startDate") == today), 0)}
        return entry, None


REPORT_FRESH = 15 * 60   # a tool's report older than this is shown as stale (AssCode admission uses the same age)
CLAUDE_REPORT_SRC = "Claude Code status line (rate_limits), through contents/helper/claude_statusline.py"


class ClaudeLimits:
    """Claude Code's built-in /usage command. No model prompts or direct HTTP."""
    INTERVAL = 300
    RETRY = 60

    def __init__(self):
        self.binary = shutil.which('claude')
        self.next = 0
        self.busy = False
        self.snapshot = ([], 'waiting for Claude Code /usage' if self.binary else 'Claude Code is not installed')

    def poll(self, force=False):
        if not self.binary or self.busy or (not force and time.monotonic() < self.next):
            return
        self.busy = True
        self.next = time.monotonic() + self.INTERVAL
        threading.Thread(target=self._query, daemon=True).start()

    def _query(self):
        try:
            # Run outside any project, with no inherited provider overrides, tools or MCP servers.
            env = {k: os.environ[k] for k in ('HOME', 'PATH', 'CLAUDE_CONFIG_DIR') if k in os.environ}

            def run(*args):
                return subprocess.run([self.binary, *args], cwd='/', env=env, stdin=subprocess.DEVNULL,
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=20,
                                      check=True, text=True).stdout

            version = re.match(r'^(\d+)\.(\d+)\.(\d+)\b', run('--version'))
            if not version or tuple(map(int, version.groups())) < (2, 1, 352):
                self.snapshot = ([], 'Claude Code 2.1.352 or later required for structured /usage')
                return
            auth = json.loads(run('auth', 'status', '--json'))
            if auth.get('loggedIn') is not True or auth.get('authMethod') != 'claude.ai':
                self.snapshot = ([], 'Claude Code requires a Claude plan login')
                return
            stream = run('-p', '/usage', '--verbose', '--output-format', 'stream-json', '--no-session-persistence',
                         '--tools', '', '--strict-mcp-config', '--setting-sources', '')
            self.snapshot = (self.parse(stream, time.time()), None)
        except Exception as exc:
            # Never publish raw CLI output. Discard previous billing evidence on failure.
            # InvalidLimit carries only this file's own wording, so it may say which rule refused the report.
            why = str(exc) if isinstance(exc, InvalidLimit) else type(exc).__name__
            self.snapshot = ([], 'Claude Code /usage unavailable (%s)' % why)
            # Ask again soon: a report taken as a window rolls over carries the old reset time.
            self.next = time.monotonic() + self.RETRY
        finally:
            self.busy = False

    @staticmethod
    def parse(stream, now):
        events = [json.loads(line) for line in stream.splitlines() if line.strip()]
        result = events[-1]
        if (result.get('type') != 'result' or result.get('subtype') != 'success' or result.get('is_error')
                or result.get('total_cost_usd') != 0 or result.get('num_turns') != 0):
            raise InvalidLimit('expected a successful zero-turn report')
        report, = [e['usage_report'] for e in events if e.get('type') == 'assistant' and 'usage_report' in e]
        rates = report['rate_limits']
        credits = (rates.get('extra_usage') or {}).get('is_enabled')
        entries = {}
        for row in rates['limits']:
            scope = row.get('scope') or {}
            model = (scope.get('model') or {}).get('display_name')
            if scope.get('surface') or (model and not re.fullmatch('[A-Za-z0-9-]+', model)):
                raise InvalidLimit('unsupported scope')
            kind = row['kind']
            if kind == 'session' and not model and row['group'] == 'session':
                key, label = 'five_hour', '5 h'
            elif kind == ('weekly_scoped' if model else 'weekly_all') and row['group'] == 'weekly':
                key, label = 'seven_day', 'Week'
            else:
                raise InvalidLimit('unknown Claude limit')
            used = used_percent(row, 'percent')
            reset = row['resets_at']
            if reset is not None:
                dt = datetime.datetime.fromisoformat(reset.replace('Z', '+00:00'))
                if not dt.tzinfo or dt.timestamp() <= now:
                    raise InvalidLimit('invalid reset')
                reset = dt.timestamp()
            elif used != 0:
                # An unused window has no reset time yet, also when it is the limit marked active.
                raise InvalidLimit('missing reset')
            slug = 'claude_' + model.lower() if model else 'claude'
            entry = entries.setdefault(slug, {'key': slug, 'name': 'Claude ' + model if model else 'Claude',
                                              'src': 'Claude Code /usage', 'updated': now, 'windows': []})
            if any(w['key'] == key for w in entry['windows']):
                raise InvalidLimit('duplicate limit')
            entry['windows'].append({'key': key, 'label': label, 'used': used,
                                     'remaining': 100 - used, 'resets_at': reset})
        if len(entries['claude']['windows']) != 2:
            raise InvalidLimit('incomplete Claude windows')
        if isinstance(credits, bool):
            entries['claude']['credits_enabled'] = credits
        # Keep Fable admission closed if its separate allowance was omitted.
        entries.setdefault('claude_fable', {'key': 'claude_fable', 'name': 'Claude Fable', 'windows': [],
                                            'src': 'Claude Code /usage', 'updated': now,
                                            'unavailable': 'Claude Code did not report a Fable allowance',
                                            'error': 'no Fable limit in Claude Code /usage'})
        return list(entries.values())

    def entries(self, now):
        rows, error = self.snapshot
        if error:
            return [], error
        if any(now < t['updated'] or now - t['updated'] > REPORT_FRESH or any(
                w['resets_at'] is not None and w['resets_at'] <= now for w in t['windows'])
               for t in rows if t['windows']):
            return [], 'Claude Code /usage needs a fresh report'
        return rows, None


def read_limits(now):
    """Plan limits shared by a tool through a file in the runtime directory.

    Nothing here is measured or estimated by this helper: each file holds the
    percentages a tool itself reported (for Claude Code, `rate_limits` passed
    to a status-line command). A window whose reset time has passed is dropped,
    because the number in it no longer describes the current window. This is the
    display fallback for Claude plan limits: the helper never reads Claude's login.
    """
    names = {"claude": "Claude", "codex": "Codex"}
    labels = (("five_hour", "5 h"), ("seven_day", "Week"))
    base = os.environ.get("XDG_RUNTIME_DIR") or ""
    tools = []
    for path in sorted(glob.glob(os.path.join(base, "usage-meter", "limits-*.json"))) if base else []:
        try:
            if os.stat(path).st_uid != os.getuid():
                continue
            with open(path, "r", encoding="utf-8") as f:
                data = json.load(f)
            key = str(data.get("tool") or os.path.basename(path)[7:-5])
            windows = []
            for wkey, label in labels:
                window = (data.get("windows") or {}).get(wkey)
                if window is None:
                    continue
                used = used_percent(window, "used_percentage")
                resets = window.get("resets_at")
                resets = float(resets) if isinstance(resets, (int, float)) else None
                if resets is not None and resets <= now:
                    continue
                windows.append({"key": wkey, "label": label, "used": round(used, 1),
                                "remaining": round(max(0.0, 100.0 - used), 1), "resets_at": resets})
            if windows:
                updated = float(data.get("updated") or os.stat(path).st_mtime)
                tools.append({"key": key, "name": names.get(key, key), "src": "%s (%s)" % (data.get("source") or "tool report", path),
                              "updated": updated, "stale": now - updated > REPORT_FRESH, "windows": windows})
        except (OSError, ValueError, KeyError, TypeError):
            continue
    if not any(t["key"] == "claude" for t in tools):
        # Never let the Claude rows vanish silently: say where the numbers come from and how to get them.
        note = ("No current report from Claude Code. Its status line reports the 5-hour and weekly windows while "
                "Claude Code runs; open Claude Code once (with the Usage Meter status line set up) to update them.")
        tools.append({"key": "claude", "name": "Claude", "windows": [], "src": CLAUDE_REPORT_SRC,
                      "error": "no current report from Claude Code", "unavailable": note})
    return {"ok": any(t["windows"] for t in tools), "tools": tools}


def _bucket():
    return {"input": 0, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": 0, "requests": 0}


def _add(bucket, rec):
    bucket["input"] += rec[2]
    bucket["output"] += rec[3]
    bucket["reasoning"] += rec[4]
    bucket["cache_read"] += rec[5]
    bucket["cache_write"] += rec[6]
    bucket["requests"] += 1


class Ai:
    WINDOWS = ("h5", "today", "d7")

    def __init__(self, enabled, active_minutes, live_limits=False):
        self.claude = ClaudeLimits() if live_limits and "claude" in enabled else None
        self.codex = CodexLimits() if live_limits and "codex" in enabled else None
        # Codex CLI token logs are not parsed (format unverified), so it has no row; its plan limits come from CodexLimits.
        self.sources = [s for s in (ClaudeCode(), OpenCode()) if s.key in enabled]
        self.active_window = active_minutes * 60
        self.result = {"ok": False, "why": "not sampled yet", "tools": []}

    def _limits(self, now, force=False):
        limits = read_limits(now)
        reasons = []
        if self.claude:
            self.claude.poll(force)
            rows, error = self.claude.entries(now)
            if rows:
                limits['tools'] = [t for t in limits['tools'] if t['key'] != 'claude'
                                   and not t['key'].startswith('claude_')] + rows
            else:
                for t in limits['tools']:
                    if t['key'] == 'claude':
                        t['error'] = error
                        if not t['windows']:
                            t['unavailable'] = error
                reasons.append(error)
        if self.codex:
            # A file must not restore admission when the live reading is unavailable.
            limits["tools"] = [t for t in limits["tools"] if t["key"] != "codex"]
            self.codex.poll(force)
            entry = self.codex.entry(now)
            if entry:
                limits["tools"].append(entry)
            else:
                why = self.codex.error or "waiting for the first answer"
                reasons.append("ChatGPT: %s." % why)
                # Keep the row, so AssCode says why instead of leaving ChatGPT out.
                limits["tools"].append({"key": "codex", "name": "ChatGPT", "windows": [], "error": why,
                                        "unavailable": why, "src": "codex app-server"})
        limits["tools"].sort(key=lambda t: t["key"])
        limits["ok"] = bool(limits["tools"])
        if reasons:
            limits["why"] = " ".join(reasons)
        elif limits["ok"]:
            limits.pop("why", None)
        have = {t["key"] for t in limits["tools"]}
        notes = []
        for source in self.sources:
            note = getattr(source, "limit_note", None)
            # OpenCode's record of a ChatGPT limit error is only a stand-in
            # for when the real allowance is not available.
            if note and "codex" not in have:
                notes.append(note(now))
        limits["notes"] = [n for n in notes if n]
        return limits

    def collect(self):
        now = time.time()
        local_now = datetime.datetime.now()
        midnight = local_now.replace(hour=0, minute=0, second=0, microsecond=0).timestamp()
        starts = {"h5": now - FIVE_H, "today": midnight, "d7": now - WEEK}
        opencode_ok = False
        tools = []
        errors = {}
        for source in self.sources:
            try:
                errors[source.key] = source.update(now)
            except Exception as e:  # never let one tool break the others
                errors[source.key] = "%s: %s" % (type(e).__name__, e)
            if source.key == "opencode" and errors[source.key] is None:
                opencode_ok = True

        combined = {w: _bucket() for w in self.WINDOWS}
        hourly = [0] * 24        # input+output per hour, oldest first, combined & de-duplicated
        sessions_all = set()
        last_all = None
        overlap_note = None
        for source in self.sources:
            err = errors[source.key]
            tool = {"key": source.key, "name": source.name, "src": source.src, "ok": err is None}
            if err is not None:
                tool["why"] = err
                tools.append(tool)
                continue
            totals = {w: _bucket() for w in self.WINDOWS}
            models = {}
            sessions = set()
            last = None
            dup = 0
            for rec in source.all():
                ts = rec[0]
                # Requests that OpenCode sent through the Claude Code SDK are
                # logged by both tools; count them once in the combined total.
                duplicate = source.key == "claude" and opencode_ok and rec[8] == "opencode"
                if duplicate:
                    dup += 1
                model = models.get(rec[1])
                if model is None:
                    model = models[rec[1]] = {"model": rec[1], "last": ts,
                                              "win": {w: _bucket() for w in self.WINDOWS}}
                model["last"] = max(model["last"], ts)
                for w in self.WINDOWS:
                    if ts >= starts[w]:
                        _add(totals[w], rec)
                        _add(model["win"][w], rec)
                        if not duplicate:
                            _add(combined[w], rec)
                if not duplicate and ts >= now - 86400:
                    slot = 23 - int((now - ts) // 3600)
                    if 0 <= slot < 24:
                        hourly[slot] += rec[2] + rec[3]
                if last is None or ts > last:
                    last = ts
                if ts >= now - self.active_window:
                    sessions.add(rec[7])
                    if not duplicate:
                        sessions_all.add((source.key, rec[7]))
            if last is not None and (last_all is None or last > last_all):
                last_all = last
            tool.update({"fields": source.fields, "win": totals,
                         "models": sorted(models.values(), key=lambda m: m["win"]["d7"]["output"] + m["win"]["d7"]["input"],
                                          reverse=True),
                         "last": last, "active_sessions": len(sessions), "duplicates": dup})
            if dup:
                overlap_note = ("%d Claude Code requests in the last 7 days were sent by OpenCode and are in both "
                                "logs; the combined total counts them once (from OpenCode)." % dup)
            tools.append(tool)

        any_ok = any(t["ok"] for t in tools)
        self.result = {
            "ok": any_ok, "tools": tools, "combined": combined, "hourly": hourly,
            "last": last_all, "active_sessions": len(sessions_all),
            "active_minutes": self.active_window // 60, "overlap": overlap_note,
            "sampled": now,
            "limits": self._limits(now),
        }
        if not any_ok:
            self.result["why"] = "no AI tool data source available"
        return self.result


# --------------------------------------------------------------------------
# Main loop
# --------------------------------------------------------------------------

def runtime_dir():
    base = os.environ.get("XDG_RUNTIME_DIR")
    if not base or not os.path.isdir(base):
        raise SystemExit("XDG_RUNTIME_DIR is not set; refusing to write state anywhere else")
    path = os.path.join(base, "usage-meter")
    os.makedirs(path, mode=0o700, exist_ok=True)
    os.chmod(path, 0o700)
    return path


def write_state(path, text):
    tmp = path + ".tmp"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.write(fd, text.encode("utf-8"))
    finally:
        os.close(fd)
    os.replace(tmp, path)


def state_has_live_limits(state_path):
    try:
        with open(state_path, encoding="utf-8") as f:
            return bool(json.load(f).get("live_limits"))
    except (OSError, ValueError):
        return False


def wait_for_lock(lock, state_path, parent, live, takeover):
    """One writer at a time. Extra instances (a second widget) wait as standby and
    take over if the writer goes away. A standby with live limits asks a writer
    without them to step aside. False when the process that started us is gone."""
    global STATE_OWNED
    while True:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            STATE_OWNED = state_path
            return True
        except OSError:
            if os.getppid() != parent:
                return False
            if live and not state_has_live_limits(state_path):
                try:
                    os.close(os.open(takeover, os.O_WRONLY | os.O_CREAT, 0o600))
                except OSError:
                    pass
            time.sleep(2.0)


def local_profile():
    """The packaged service and the widget must also respect local-only profiles."""
    import tomllib
    config = os.environ.get("XDG_CONFIG_HOME", "")
    if not os.path.isabs(config):
        config = os.path.expanduser("~/.config")
    try:
        with open(os.path.join(config, "asscode", "providers.toml"), "rb") as stream:
            return tomllib.load(stream).get("local_only", False) is not False
    except FileNotFoundError:
        return False
    except (ValueError, OSError):
        return True


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--once", action="store_true")
    ap.add_argument("--daemon", action="store_true")
    ap.add_argument("--fast", type=float, default=1.0, help="CPU/GPU/network interval, seconds")
    ap.add_argument("--slow", type=float, default=5.0, help="per-app VRAM and disk interval, seconds")
    ap.add_argument("--ai", type=float, default=45.0, help="AI usage interval, seconds")
    ap.add_argument("--tools", default="claude,opencode,codex")
    ap.add_argument("--active-minutes", type=int, default=15)
    ap.add_argument("--no-ai", action="store_true")
    ap.add_argument("--no-gpu", action="store_true")
    ap.add_argument("--live-limits", action="store_true",
                    help="query Claude Code /usage and the Codex CLI app server (off by default)")
    args = ap.parse_args()
    if local_profile():
        args.no_ai = True
        args.live_limits = False
    fast = min(60.0, max(0.5, args.fast))
    slow = max(fast, args.slow)
    ai_every = max(10.0, args.ai)

    state_path = None
    lock = None
    parent = os.getppid()
    takeover = None
    if args.daemon:
        directory = runtime_dir()
        state_path = os.path.join(directory, "state.json")
        # A writer without plan limits hands over to a waiting instance that has
        # them (the login service or a widget with live limits switched on), so
        # whichever instance started first cannot hide the limits.
        takeover = os.path.join(directory, "takeover")
        lock = os.open(os.path.join(directory, "lock"), os.O_WRONLY | os.O_CREAT, 0o600)
        if not wait_for_lock(lock, state_path, parent, args.live_limits, takeover):
            return 0
    system = System()
    gpu = None if args.no_gpu else Gpu()
    ai = None if args.no_ai else Ai({t.strip() for t in args.tools.split(",") if t.strip()}, max(1, args.active_minutes), args.live_limits)
    try:
        os.nice(5)
    except OSError:
        pass

    if args.once:
        system.collect(True)
        if gpu:
            gpu.collect(True)
        time.sleep(0.5)

    last_slow = last_ai = None
    ai_data = {"ok": False, "why": "disabled in settings", "tools": []}
    seq = 0
    next_tick = time.monotonic()
    while True:
        mono = time.monotonic()
        do_slow = last_slow is None or mono - last_slow >= slow - 0.01 or args.once
        if do_slow:
            last_slow = mono
        if ai is not None and do_slow and local_profile():
            ai = None
            ai_data = {"ok": False, "why": "local-only profile", "tools": []}
        if ai is not None and (last_ai is None or mono - last_ai >= ai_every - 0.01):
            last_ai = mono
            ai_data = ai.collect()
        elif ai is not None and do_slow and "limits" in ai_data:
            # Limits arrive from a background query; pick them up between AI scans.
            # A manual refresh is requested by touching a file next to the state.
            force = False
            if state_path:
                request = os.path.join(os.path.dirname(state_path), "refresh")
                if os.path.exists(request):
                    force = True
                    try:
                        os.unlink(request)
                    except OSError:
                        pass
            ai_data["limits"] = ai._limits(time.time(), force)
        if takeover and not args.live_limits and os.path.exists(takeover):
            # Hand the state file to the instance with plan limits; wait as standby.
            global STATE_OWNED
            STATE_OWNED = None
            fcntl.flock(lock, fcntl.LOCK_UN)
            time.sleep(3.0)
            try:
                os.unlink(takeover)
            except OSError:
                pass
            if not wait_for_lock(lock, state_path, parent, False, takeover):
                return 0
            next_tick = time.monotonic()
            continue
        if takeover and args.live_limits and os.path.exists(takeover):
            try:
                os.unlink(takeover)
            except OSError:
                pass
        seq += 1
        state = {"v": 1, "helper": VERSION, "seq": seq, "ts": round(time.time(), 3), "pid": os.getpid(),
                 "live_limits": bool(ai is not None and args.live_limits),
                 "interval": {"fast": fast, "slow": slow, "ai": ai_every},
                 "system": system.collect(do_slow),
                 "gpu": gpu.collect(do_slow) if gpu else {"present": bad("settings", "GPU section disabled")},
                 "ai": ai_data}
        text = json.dumps(state, separators=(",", ":"))
        if state_path:
            write_state(state_path, text)
        else:
            try:
                sys.stdout.write(text + "\n")
                sys.stdout.flush()
            except BrokenPipeError:
                return 0
        if args.once:
            return 0
        if os.getppid() != parent:
            # The widget (plasmashell) that started us is gone.
            return 0
        next_tick += fast
        delay = next_tick - time.monotonic()
        if delay < 0:
            next_tick = time.monotonic()
            delay = 0
        time.sleep(delay)


def _terminate(signum, frame):
    raise KeyboardInterrupt


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, _terminate)
    signal.signal(signal.SIGHUP, _terminate)
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(0)
    finally:
        if STATE_OWNED:
            try:
                os.unlink(STATE_OWNED)
            except OSError:
                pass
