#!/usr/bin/env python3
"""Regenerates the reference data for tests/audio_graph.str.

Every expected value comes from the real miniaudio 0.11.26, built from miniaudio.h with MSVC
(run from a "x64 Native Tools" prompt, with miniaudio.h in the include path):

    cl /nologo /O1 /fp:precise /I<dir of miniaudio.h> /Fe:refgraph.exe refgraph.c

refgraph.exe (refgraph.c in this folder) runs one node graph scenario and writes two files
next to the prefix it is given:

    graph_<scenario>.f32   every sample the graph produced, little-endian float32
    graph_<scenario>.i64   the integers the scenario recorded (frames read per block, graph
                           time, result codes, node times, states), little-endian int64

tests/audio_graph.str builds the same graphs in the same order with the Strata port and
compares both files bit for bit. Nothing here depends on the port.

usage (from the repository root):
    python tests/fixtures/audio/gen_graph.py --refgraph path/to/refgraph.exe [--only name,name]
"""
import argparse
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))

# The scenario names refgraph.c understands (see its main()).
SCENARIOS = [
    "basic_ps0", "basic_ps128", "basic_ps480", "basic_ps512",
    "fan_ps0", "fan_ps256",
    "chain_ps0", "chain_ps100",
    "delay_tail", "delay_detach",
    "start_stop_ps0", "start_stop_ps64", "start_stop2",
    "time_jump", "state", "volume",
    "upmix", "detach",
    "multibus_ps0", "multibus_ps100",
    "rates_ps0", "rates_ps300",
    "nullinput", "silent_ab", "silent_ba",
    "eos", "loop", "nested", "stack_full", "errors",
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--refgraph", required=True, help="path to refgraph.exe")
    ap.add_argument("--only", default="", help="comma separated scenario names")
    args = ap.parse_args()
    names = [n for n in args.only.split(",") if n] or SCENARIOS
    bad = [n for n in names if n not in SCENARIOS]
    if bad:
        sys.exit("unknown scenario(s): " + ", ".join(bad))
    for name in names:
        prefix = os.path.join(HERE, "graph_" + name)
        out = subprocess.run([args.refgraph, name, prefix], capture_output=True, text=True)
        if out.returncode != 0:
            sys.exit("refgraph %s failed: %s%s" % (name, out.stdout, out.stderr))
        print(out.stdout.strip())


if __name__ == "__main__":
    main()
