#!/usr/bin/env bash
# Prints the id of the simulator the tests and the walks run on: the first iPhone of the newest
# iOS runtime that the selected Xcode's simulator SDK supports. Every Xcode on a Mac shares the
# runtimes, so a newer Xcode can add ones that this SDK cannot run on.
#
# usage: mobile/ios/pick-simulator.sh
set -euo pipefail

sdk="$(xcrun --sdk iphonesimulator --show-sdk-version)"
xcrun simctl list devices available --json | python3 -I -c '
import json, sys

sdk = tuple(int(p) for p in sys.argv[1].split(".")[:2])
best = None
for runtime, devices in json.load(sys.stdin)["devices"].items():
    if ".SimRuntime.iOS-" not in runtime:
        continue
    version = tuple(int(p) for p in runtime.rsplit("iOS-", 1)[1].split("-") if p.isdigit())
    if version[:2] > sdk:
        continue
    for device in devices:
        if device["name"].startswith("iPhone") and (best is None or version > best[0]):
            best = (version, device["udid"])
if best is None:
    sys.exit("pick-simulator.sh: no available iPhone simulator for SDK " + sys.argv[1])
print(best[1])
' "$sdk"
