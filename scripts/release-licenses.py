"""Bundle license and attribution texts for the locked release dependency graph."""

import argparse
import json
import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
LICENSE_PREFIXES = (
    "LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE", "OFL",
    "THIRD_PARTY_NOTICES",
)


def release_packages(metadata):
    nodes = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    members = set(metadata["workspace_members"])
    pending = list(members)
    seen = set()
    while pending:
        package_id = pending.pop()
        if package_id in seen:
            continue
        seen.add(package_id)
        pending.extend(
            dep["pkg"] for dep in nodes[package_id]
            if any(kind["kind"] is None for kind in dep["dep_kinds"])
        )
    return sorted(
        (package for package in metadata["packages"] if package["id"] in seen - members),
        key=lambda package: (package["name"], package["version"]),
    )


def license_files(package, directory):
    files = set()
    if package["license_file"]:
        files.add(directory / package["license_file"])
    for path in directory.rglob("*"):
        if path.name.upper().startswith(LICENSE_PREFIXES) and path.is_file():
            files.add(path)
    if (package["source"] or "").startswith("git+"):
        # A git workspace can put the crate's primary license at its checkout root.
        checkout = next((parent for parent in directory.parents if (parent / ".git").exists()), None)
        if checkout and checkout != directory:
            files.update(
                path for path in checkout.iterdir()
                if path.name.upper().startswith(LICENSE_PREFIXES) and path.is_file()
            )
    return sorted(files)


def packaged_revision(directory):
    path = directory / ".cargo_vcs_info.json"
    if path.is_file():
        return json.loads(path.read_text(encoding="utf-8")).get("git", {}).get("sha1")
    return None


def source_reference(package, revision):
    source = package["source"]
    if source and source.startswith("git+"):
        url, _, commit = source.removeprefix("git+").partition("#")
        return f"{url.split('?')[0]} (commit {commit})"
    if source and source.startswith("registry+https://github.com/rust-lang/crates.io-index"):
        url = f"https://crates.io/crates/{package['name']}/{package['version']}"
        if package["repository"]:
            url += f"; {package['repository']}"
            if revision:
                url += f" (commit {revision})"
        return url
    return package["repository"] or source or "Loomterm source repository"


def notice_text(target, metadata):
    texts = {}
    supplements = json.loads(
        (ROOT / "packaging/licenses/archive-omissions.json").read_text(encoding="utf-8")
    )

    def register(text):
        text = text.rstrip()
        if text not in texts:
            texts[text] = len(texts) + 1
        return f"#{texts[text]}"

    inventory = []
    for path in (
        ROOT / "LICENSE-GHOSTTY",
        ROOT / "assets/themes/LICENSE",
        *sorted((ROOT / "assets/fonts").glob("*LICENSE.txt")),
        *((ROOT / "packaging/linux/FreeType-LICENSE.txt", ROOT / "vendor/xim-ctext/tables/LICENSE")
          if "linux" in target else ()),
    ):
        inventory.append(f"{path.relative_to(ROOT).as_posix()}: {register(path.read_text(encoding='utf-8'))}")

    packages = release_packages(metadata)
    for package in packages:
        directory = Path(package["manifest_path"]).parent
        name = package["name"]
        version = package["version"]
        revision = packaged_revision(directory)
        source = source_reference(package, revision)
        references = [
            register(path.read_text(encoding="utf-8-sig", errors="replace"))
            for path in license_files(package, directory)
        ]
        for url, index in supplements["sources"].get(
            f"{name}@{version}", supplements["sources"].get(revision, [])
        ):
            references.append(f"{register(supplements['texts'][index])} ({url})")
        if not references:
            references.append("License text omitted by the source package; see its license declaration above")
        inventory.extend((
            f"{name} {version}: {package['license'] or 'see supplied license text'}",
            f"  {source}",
            f"  {', '.join(dict.fromkeys(references))}",
        ))

    lines = [
        f"Loomterm third-party notices for {target}",
        "",
        "Loomterm is based on ELYTerminal. Its MIT copyright is in LICENSE.",
        "Dependency entries are resolved from Cargo.lock for the release target.",
        "",
        *inventory,
    ]
    for text, index in texts.items():
        lines.extend(("", "=" * 72, f"License text #{index}", "", text))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", help="Cargo target triple for the package")
    parser.add_argument("output", type=Path, help="write the license notice here")
    args = parser.parse_args()
    metadata = subprocess.check_output(
        [os.environ.get("CARGO", "cargo"), "metadata", "--locked", "--format-version", "1",
         "--filter-platform", args.target],
        cwd=ROOT,
    )
    args.output.write_text(notice_text(args.target, json.loads(metadata)), encoding="utf-8")


if __name__ == "__main__":
    main()
