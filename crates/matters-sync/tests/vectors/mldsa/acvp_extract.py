#!/usr/bin/env python3
"""Extract the ML-DSA-87 groups Matters relies on from NIST's ACVP-Server
vectors (#300): pure ML-DSA with a context string, the external interface,
as matters-sync signs every record, control and session.

    python3 -I acvp_extract.py <keyGen.json> <sigGen.json> <sigVer.json>

Each argument is an `internalProjection.json` from
https://github.com/usnistgov/ACVP-Server at the commit named below, under
gen-val/json-files/ML-DSA-{keyGen,sigGen,sigVer}-FIPS204/. The script checks
each file's SHA-256 against the pinned one, keeps the selected groups whole
and writes acvp-mldsa87.json beside itself. Standard library only.
"""
import hashlib
import json
import sys
from pathlib import Path

COMMIT = "c719d09ba78c58c8a2083f0967c23fafb2e088bc"
SOURCES = {
    "keyGen": ("ML-DSA-keyGen-FIPS204", "d4f2771fcb883f8cb77503b6e10416b0e2d4f7c20f5cd4998fa387a3b8ac9c8c"),
    "sigGen": ("ML-DSA-sigGen-FIPS204", "ba88872cab864233a00a440bd8702fc6592ab28c46f556d608c82e36a6b0d3b6"),
    "sigVer": ("ML-DSA-sigVer-FIPS204", "4854f7925098fab1a5d934ad9d18c7173588257fded326749977630d5fe9173a"),
}


def selected(mode, group):
    if group.get("parameterSet") != "ML-DSA-87":
        return False
    if mode == "keyGen":
        return True
    return (group.get("signatureInterface"), group.get("preHash"), group.get("externalMu")) == ("external", "pure", False)


def main(paths):
    if len(paths) != 3:
        raise SystemExit(__doc__)
    out = {"source": "https://github.com/usnistgov/ACVP-Server", "commit": COMMIT,
           "selection": "ML-DSA-87; keyGen: every group; sigGen and sigVer: external interface, pure, with context",
           "files": {}, "groups": {}}
    for mode, path in zip(("keyGen", "sigGen", "sigVer"), paths):
        name, sha256 = SOURCES[mode]
        raw = Path(path).read_bytes()
        if hashlib.sha256(raw).hexdigest() != sha256:
            raise SystemExit(f"{path} is not the pinned {name}/internalProjection.json")
        out["files"][mode] = {"path": f"gen-val/json-files/{name}/internalProjection.json", "sha256": sha256}
        groups = [g for g in json.loads(raw)["testGroups"] if selected(mode, g)]
        out["groups"][mode] = groups
        print(f"{mode}: {len(groups)} groups, {sum(len(g['tests']) for g in groups)} cases")
    Path(__file__).with_name("acvp-mldsa87.json").write_text(json.dumps(out, indent=1) + "\n")


if __name__ == "__main__":
    main(sys.argv[1:])
