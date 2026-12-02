import argparse
from fnmatch import fnmatchcase
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
FULL = ("Cargo.toml", "Cargo.lock", "*/Cargo.toml", "*/Cargo.lock", "rust-toolchain.toml", "rustfmt.toml", "clippy.toml",
        "third_party/*", ".github/workflows/*", "scripts/ci/gpui-*", "scripts/gpui-checks.sh")
BUNDLE = ("Cargo.toml", "Cargo.lock", "*/Cargo.toml", "*/Cargo.lock", "third_party/gpui/*", "scripts/build-gpui-macos*",
          "scripts/release/gpui-*", "resources/*", "*/resources/*", "*/icons/*", "*.icns",
          "*.xcassets/*")
MAC_ONLY = ("crates/ardia-app/src/webkit/*", "crates/ardia-app/swift/*", "*.mm", "*.swift",
            "*_macos.rs", "scripts/build-gpui-macos*")
PORTABLE = {
    "state": ("ardia-state",),
    "support": ("ardia-engine", "ardia-profile", "ardia-telemetry", "ardia-theme"),
    "ui": ("ardia-ui",),
}
NATIVE = {
    "app-unit": ("ardia-app",),
    "app-race-1": ("ardia-app",),
    "app-race-2": ("ardia-app",),
    "app-race-3": ("ardia-app",),
    "app-race-4": ("ardia-app",),
    "app-integration-1": ("ardia-app",),
    "app-integration-2": ("ardia-app",),
    "app-integration-3": ("ardia-app",),
    "ui-native": ("ardia-ui",),
    "support-native": PORTABLE["support"] + PORTABLE["state"] + ("ardia-app-host",),
    "visual": ("ardia-ui",),
}


def cargo_packages():
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT,
    ))
    return {
        Path(package["manifest_path"]).parent.relative_to(ROOT).as_posix(): package
        for package in metadata["packages"]
        if package["id"] in metadata["workspace_members"]
        and Path(package["manifest_path"]).relative_to(ROOT).parts[0] == "crates"
    }


def matches(path, patterns):
    return any(fnmatchcase(path, pattern) for pattern in patterns)


def reverse_closure(packages, touched):
    scoped = set(touched)
    while True:
        dependents = {
            path for path, package in packages.items()
            if any(
                dependency.get("path") and Path(dependency["path"]).is_relative_to(ROOT)
                and Path(dependency["path"]).relative_to(ROOT).as_posix() in scoped
                for dependency in package["dependencies"]
            )
        }
        if dependents <= scoped:
            return scoped
        scoped |= dependents


def plan(packages, paths, full=False):
    touched = {package for package in packages if any(path.startswith(package + "/") for path in paths)}
    if full or any(matches(path, FULL) or not any(path.startswith(owner + "/") for owner in packages)
                   for path in paths):
        selected = set(packages)
    else:
        selected = reverse_closure(packages, touched)
    names = sorted(packages[path]["name"] for path in selected)
    routed = {name for lanes in (NATIVE, PORTABLE) for members in lanes.values() for name in members}
    if missing := set(names) - routed:
        raise ValueError(f"GPUI test lanes are missing crates: {', '.join(sorted(missing))}")
    portable = [{"lane": lane, "cache": lane, "crates": ",".join(p for p in names if p in members),
                 "runner": "blacksmith-16vcpu-ubuntu-2404" if lane == "ui" else "blacksmith-4vcpu-ubuntu-2404"}
                for lane, members in PORTABLE.items() if set(names) & set(members)]
    native = [{"lane": lane, "cache": "app-unit" if lane.startswith("app-race-") else lane,
               "crates": ",".join(p for p in names if p in members)}
              for lane, members in NATIVE.items() if set(names) & set(members)]
    if names:
        native.append({"lane": "docs", "cache": "docs", "crates": ",".join(names)})
    native.append({"lane": "attached", "cache": "attached", "crates": "gpui_platform"})
    for job in native:
        cores = 12 if job["lane"].startswith("app-") or job["lane"] == "visual" else 6
        job["runner"] = f"blacksmith-{cores}vcpu-macos-27"
    bundle = full or any(matches(path, BUNDLE) for path in paths)
    return {
        "native": {"include": native},
        "portable": {"include": portable},
        "bundle": bundle,
        "plugin_host": not bundle and any(path.startswith("packages/plugin-broker/") for path in paths),
        "desktop": full or not paths or not all(matches(path, MAC_ONLY) for path in paths),
        "crates": names,
        "full": selected == set(packages),
    }


def main():
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--base")
    group.add_argument("--full", action="store_true")
    args = parser.parse_args()
    paths = []
    if args.base:
        changed = subprocess.check_output(
            ["git", "diff", "--name-only", "--no-renames", "-z", args.base, "HEAD"], cwd=ROOT,
        )
        paths = [os.fsdecode(path) for path in changed.split(b"\0") if path]
    data = plan(cargo_packages(), paths, args.full)
    print(json.dumps(data, indent=2))
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a") as stream:
            for name, value in data.items():
                stream.write(f"{name}={json.dumps(value, separators=(',', ':'))}\n")
            stream.write(f"has_portable={json.dumps(bool(data['portable']['include']))}\n")
            stream.write("lanes=" + json.dumps(
                [item["lane"] for key in ("native", "portable") for item in data[key]["include"]],
                separators=(",", ":"),
            ) + "\n")


if __name__ == "__main__":
    main()
