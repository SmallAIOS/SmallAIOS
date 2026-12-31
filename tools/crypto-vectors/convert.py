#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Turn the official cryptographic test vectors into compact test data.

    tools/crypto-vectors/fetch.sh DIR
    python3 -I tools/crypto-vectors/convert.py DIR security/testdata/crypto
    python3 -I tools/crypto-vectors/convert.py --verify security/testdata/crypto

The input files are pinned by SHA-256 (`SOURCES`), so the same input gives the
same output, byte for byte. `--verify` needs no download: it checks the files
in the repository against `MANIFEST.txt`.

Only the parameter sets that we ship are taken over. Cases of these sets that
our interface cannot express become `S` lines with their number and the reason;
the tests assert those numbers too. Nothing is dropped silently.

Output format, one record per line, read by `security/src/crypto/kat/mod.rs`:

    # comment (source, licence)
    & <n> <hex>                          value used more than once, as `&n` below
    T <group> tc=<id> <key>=<value> ...  one test case
    S <group> <count> <reason>           cases that cannot run
"""

import collections
import hashlib
import json
import os
import sys

ACVP_COMMIT = "3adf0837732eab0f801b387692b2db2166687208"
WYCHE_COMMIT = "cb2308fa39a7451e03405ef4796d62dc9924d82d"
ACVP_URL = (
    "https://raw.githubusercontent.com/usnistgov/ACVP-Server/"
    + ACVP_COMMIT
    + "/gen-val/json-files/%s/internalProjection.json"
)
WYCHE_URL = (
    "https://raw.githubusercontent.com/C2SP/wycheproof/"
    + WYCHE_COMMIT
    + "/testvectors_v1/%s_test.json"
)
RFC8032_URL = "https://www.rfc-editor.org/rfc/rfc8032.txt"

LICENCE = {
    "acvp": "NIST notice, see NOTICE.md (changed: selection and format)",
    "wycheproof": "Apache-2.0, Copyright the Wycheproof authors (changed: selection and format)",
    "rfc": "RFC test vectors, IETF Trust Legal Provisions",
}

NO_BITS = "message-is-not-a-whole-number-of-bytes"
NO_SEED = "seed-of-another-length-than-the-array-that-the-interface-takes"
NO_PSS = "only-SHA-256/384/512-with-the-same-hash-in-MGF1-and-salt-length-equal-to-hash-length"
LARGE = "message-of-1-to-8-GiB,-runs-in-the-ignored-test-of-the-release-build"


class Out:
    """Collects the records of one output file."""

    def __init__(self):
        self.cases = []
        self.skipped = collections.OrderedDict()

    def case(self, group, tc, **fields):
        for key, value in fields.items():
            assert " " not in str(value) and "\n" not in str(value), (group, tc, key)
        self.cases.append((group, tc, fields))

    def skip(self, group, reason):
        key = (group, reason)
        self.skipped[key] = self.skipped.get(key, 0) + 1

    def render(self, sources):
        seen = collections.Counter()
        for _, _, fields in self.cases:
            seen.update(v for v in fields.values() if len(str(v)) >= 128)
        numbers = {}
        lines = ["# Test data for SmallAIOS, made by tools/crypto-vectors/convert.py. Do not edit."]
        for src in sources:
            lines.append("# source: " + src.url)
            lines.append("# sha256 of the source: " + src.sha256)
        for kind in sorted({s.kind for s in sources}):
            lines.append("# licence: " + LICENCE[kind])
        for group, tc, fields in self.cases:
            parts = ["T", group, "tc=%s" % tc]
            for key, value in fields.items():
                value = str(value)
                if seen[value] > 1:
                    if value not in numbers:
                        numbers[value] = len(numbers)
                        lines.append("& %d %s" % (numbers[value], value))
                    value = "&%d" % numbers[value]
                parts.append("%s=%s" % (key, value))
            lines.append(" ".join(parts))
        for (group, reason), count in self.skipped.items():
            lines.append("S %s %d %s" % (group, count, reason))
        return "\n".join(lines) + "\n"


def word(text):
    text = str(text).encode("ascii", "backslashreplace").decode("ascii")
    return "-".join(text.split()) or "-"


def hexs(value):
    return (value or "").lower()


def flag(value):
    return 1 if value else 0


def groups(doc, parameter_set=None):
    for group in doc["testGroups"]:
        if parameter_set is None or group.get("parameterSet") == parameter_set:
            yield group


# --- FIPS 202 -----------------------------------------------------------------


def hashes(out, docs):
    for name, doc in docs.items():
        for g in groups(doc):
            kind = g["testType"].lower()
            for t in g["tests"]:
                group = "%s-%s" % (name, kind)
                if kind == "mct":
                    extra = {}
                    if "maxOutLen" in g:
                        extra = {"min": g["minOutLen"], "max": g["maxOutLen"]}
                    out.case(
                        group,
                        t["tcId"],
                        msg=hexs(t["msg"]),
                        md=",".join(hexs(r["md"]) for r in t["resultsArray"]),
                        **extra,
                    )
                elif kind == "ldt":
                    m = t["largeMsg"]
                    assert m["expansionTechnique"] == "repeating" and m["contentLength"] % 8 == 0
                    out.case(
                        group,
                        t["tcId"],
                        content=hexs(m["content"]),
                        bytes=m["fullLength"] // 8,
                        md=hexs(t["md"]),
                    )
                elif t["len"] % 8:
                    out.skip(group, NO_BITS)
                else:
                    extra = {"outbits": t["outLen"]} if "outLen" in t else {}
                    out.case(
                        group,
                        t["tcId"],
                        msg=hexs(t["msg"])[: t["len"] // 4],
                        md=hexs(t["md"]),
                        **extra,
                    )


# --- ML-KEM-768 ---------------------------------------------------------------

ML_KEM_SEED_LEN = 64
ML_DSA_SEED_LEN = 32


def ml_kem_acvp(out, docs):
    for g in groups(docs.pop("keygen"), "ML-KEM-768"):
        for t in g["tests"]:
            out.case("keygen", t["tcId"], seed=hexs(t["d"] + t["z"]), ek=hexs(t["ek"]), dk=hexs(t["dk"]))
    for name, doc in docs.items():
        for g in groups(doc, "ML-KEM-768"):
            for t in g["tests"]:
                fn, tc = g["function"], t["tcId"]
                if fn == "encapsulation":
                    out.case(name + "-encaps", tc, ek=hexs(t["ek"]), m=hexs(t["m"]), c=hexs(t["c"]), k=hexs(t["k"]))
                elif fn == "decapsulation":
                    why = word(t["reason"])
                    key = (
                        {"seed": hexs(t["d"] + t["z"])}
                        if g.get("keyFormat") == "seed"
                        else {"dk": hexs(t["dk"])}
                    )
                    out.case(name + "-decaps", tc, why=why, c=hexs(t["c"]), k=hexs(t["k"]), **key)
                elif fn == "encapsulationKeyCheck":
                    out.case(name + "-ek-check", tc, ok=flag(t["testPassed"]), why=word(t["reason"]), ek=hexs(t["ek"]))
                else:
                    assert fn == "decapsulationKeyCheck", fn
                    out.case(name + "-dk-check", tc, ok=flag(t["testPassed"]), why=word(t["reason"]), dk=hexs(t["dk"]))


def ml_kem_wyche(out, docs):
    for name, doc in docs.items():
        for g in groups(doc):
            assert g["parameterSet"] == "ML-KEM-768"
            for t in g["tests"]:
                fields = {k.lower(): hexs(t[k]) for k in ("seed", "ek", "dk", "m", "c", "K") if k in t}
                if "seed" in fields and len(fields["seed"]) != 2 * ML_KEM_SEED_LEN:
                    out.skip(name, NO_SEED)
                    continue
                why = word(t.get("comment") or ",".join(t.get("flags", [])))
                out.case(name, t["tcId"], ok=flag(result(t) == "valid"), why=why, **fields)


# --- ML-DSA-65 ----------------------------------------------------------------

# Hash functions of HashML-DSA: name in hashlib, length of the digest where it
# is not fixed, and last byte of the object identifier 2.16.840.1.101.3.4.2.x.
PREHASH = {
    "SHA2-256": ("sha256", None, 1),
    "SHA2-384": ("sha384", None, 2),
    "SHA2-512": ("sha512", None, 3),
    "SHA2-224": ("sha224", None, 4),
    "SHA2-512/224": ("sha512_224", None, 5),
    "SHA2-512/256": ("sha512_256", None, 6),
    "SHA3-224": ("sha3_224", None, 7),
    "SHA3-256": ("sha3_256", None, 8),
    "SHA3-384": ("sha3_384", None, 9),
    "SHA3-512": ("sha3_512", None, 10),
    "SHAKE-128": ("shake_128", 32, 11),
    "SHAKE-256": ("shake_256", 64, 12),
}


def prehashed(t):
    """M' of HashML-DSA (FIPS 204, algorithm 4), as the internal function takes it."""
    name, length, oid = PREHASH[t["hashAlg"]]
    digest = hashlib.new(name, bytes.fromhex(t["message"]))
    digest = digest.digest(length) if length else digest.digest()
    context = bytes.fromhex(t["context"])
    return (
        bytes([1, len(context)]) + context + bytes.fromhex("06096086480165030402%02x" % oid) + digest
    ).hex()


def ml_dsa_acvp(out, docs):
    for g in groups(docs.pop("keygen"), "ML-DSA-65"):
        for t in g["tests"]:
            out.case("keygen", t["tcId"], seed=hexs(t["seed"]), pk=hexs(t["pk"]), sk=hexs(t["sk"]))
    for name, doc in docs.items():
        for g in groups(doc, "ML-DSA-65"):
            group = "%s-%s" % (name, g["signatureInterface"])
            if g["preHash"] == "preHash":
                group += "-prehash"
            elif g["externalMu"]:
                group += "-mu"
            for t in g["tests"]:
                key = {"pk": hexs(t["pk"]), "sig": hexs(t["signature"])}
                if g["signatureInterface"] == "external" and g["preHash"] == "preHash":
                    fields = {"msg": prehashed(t), **key}
                elif g["signatureInterface"] == "external":
                    fields = {"msg": hexs(t["message"]), **key, "ctx": hexs(t["context"])}
                elif g["externalMu"]:
                    fields = {"mu": hexs(t["mu"]), **key}
                else:
                    fields = {"msg": hexs(t["message"]), **key}
                if name == "sigver":
                    fields = {"ok": flag(t["testPassed"]), "why": word(t["reason"]), **fields}
                else:
                    if g.get("keyFormat") == "seed":
                        fields["seed"] = hexs(t["seed"])
                    else:
                        fields["sk"] = hexs(t["sk"])
                    fields["rnd"] = "00" * 32 if g["deterministic"] else hexs(t["rnd"])
                out.case(group, t["tcId"], **fields)


def ml_dsa_wyche(out, docs):
    for name, doc in docs.items():
        for g in groups(doc):
            for t in g["tests"]:
                if name == "sign-seed" and len(g["privateSeed"]) != 2 * ML_DSA_SEED_LEN:
                    out.skip(name, NO_SEED)
                    continue
                group = name if "msg" in t else name + "-mu"
                message = {"msg": hexs(t["msg"]), "ctx": hexs(t.get("ctx"))} if "msg" in t else {"mu": hexs(t["mu"])}
                fields = {
                    "ok": flag(result(t) == "valid"),
                    "why": word(t.get("comment", "")),
                    **message,
                    "sig": hexs(t.get("sig")),
                }
                if name == "verify":
                    fields["pk"] = hexs(g["publicKey"])
                else:
                    if name == "sign-seed":
                        fields["seed"] = hexs(g["privateSeed"])
                    else:
                        fields["sk"] = hexs(g["privateKey"])
                    fields["rnd"] = hexs(t.get("rnd")) or "00" * 32
                out.case(group, t["tcId"], **fields)


# --- Classical ----------------------------------------------------------------


def result(t):
    assert t["result"] in ("valid", "invalid", "acceptable"), t["result"]
    return t["result"]


def curves(out, docs):
    for number, fields in enumerate(rfc8032(docs["rfc8032"]), 1):
        out.case("ed25519-rfc8032", number, **fields)
    for g in groups(docs["ed25519"]):
        for t in g["tests"]:
            out.case(
                "ed25519-wycheproof",
                t["tcId"],
                res=result(t),
                why=word(",".join(t["flags"])),
                pk=hexs(g["publicKey"]["pk"]),
                msg=hexs(t["msg"]),
                sig=hexs(t["sig"]),
            )
    for g in groups(docs["x25519"]):
        for t in g["tests"]:
            out.case(
                "x25519-wycheproof",
                t["tcId"],
                res=result(t),
                why=word(",".join(t["flags"])),
                pk=hexs(t["public"]),
                sk=hexs(t["private"]),
                ss=hexs(t["shared"]),
            )


def rfc8032(text):
    """The five Ed25519 cases of RFC 8032, section 7.1."""
    start = text.rindex("7.1.  Test Vectors for Ed25519")
    end = text.index("7.2.  Test Vectors for Ed25519ctx", start)
    names = {"SECRET": "sk", "PUBLIC": "pk", "MESSAGE": "msg", "SIGNATURE": "sig"}
    cases, key = [], None
    for line in text[start:end].splitlines():
        line = line.strip()
        if line.startswith("-----TEST"):
            cases.append({})
            key = None
        elif line.split(" ")[0].rstrip(":") in names and cases:
            key = names[line.split(" ")[0].rstrip(":")]
            cases[-1][key] = ""
        elif key and line and all(c in "0123456789abcdef" for c in line):
            cases[-1][key] += line
    assert len(cases) == 5 and all(len(c) == 4 for c in cases)
    return cases


def rsa_pss(out, docs):
    for name, doc in docs.items():
        for g in groups(doc):
            bits = {"SHA-256": 256, "SHA-384": 384, "SHA-512": 512}.get(g["sha"])
            for t in g["tests"]:
                if bits is None or g["mgfSha"] != g["sha"] or g["sLen"] * 8 != bits:
                    out.skip(name, NO_PSS)
                    continue
                out.case(
                    name,
                    t["tcId"],
                    ok=flag(result(t) == "valid"),
                    why=word(t["comment"] or ",".join(t["flags"])),
                    hash=bits,
                    pk=hexs(g["publicKeyDer"]),
                    msg=hexs(t["msg"]),
                    sig=hexs(t["sig"]),
                )


# --- Files --------------------------------------------------------------------

Source = collections.namedtuple("Source", "kind path url sha256")


def acvp(name, sha256):
    return Source("acvp", "acvp/%s.json" % name, ACVP_URL % name, sha256)


def wyche(name, sha256):
    return Source("wycheproof", "wycheproof/%s.json" % name, WYCHE_URL % name, sha256)


OUTPUTS = [
    (
        "sha3.txt",
        hashes,
        [
            (
                "sha3-256",
                acvp(
                    "SHA3-256-2.0",
                    "dba4689436c7e440e61dc517210def3e8e09e50c0e9eff29ea66d89bdd0f2c63",
                ),
            ),
            (
                "sha3-512",
                acvp(
                    "SHA3-512-2.0",
                    "b0521468a178f7fd362d63319aa69b708885d08f0c71cee99ac70729f5bdf64b",
                ),
            ),
            (
                "shake128",
                acvp(
                    "SHAKE-128-1.0",
                    "ec2f9da6b146ae58fde2b73e552d3b29753fdfce7e05fbbb66329a075fa5d103",
                ),
            ),
            (
                "shake128-fips202",
                acvp(
                    "SHAKE-128-FIPS202",
                    "1cbebb33db1f7e86ca265f89705dfac95cf90e8e0807b378e088af42cd0ae5db",
                ),
            ),
            (
                "shake256",
                acvp(
                    "SHAKE-256-1.0",
                    "94d0992ed2acbebe45f359cb1ffaceaf881a170339935ba9d2d36c8388005d26",
                ),
            ),
            (
                "shake256-fips202",
                acvp(
                    "SHAKE-256-FIPS202",
                    "a9348d17e009cad62a2baa70160353f5bca936a27116f60dd5811f39b91c6991",
                ),
            ),
        ],
    ),
    (
        "ml_kem_768_acvp.txt",
        ml_kem_acvp,
        [
            (
                "keygen",
                acvp(
                    "ML-KEM-keyGen-FIPS203",
                    "1708c2d54d17a53577cd56694c002ef7a6687baaf05d567a077fee770a56d713",
                ),
            ),
            (
                "fips203",
                acvp(
                    "ML-KEM-encapDecap-FIPS203",
                    "42d4cf0816c9998fd43259ffd28773944be096a94dff2140346fa3f6de75f055",
                ),
            ),
            (
                "tr1",
                acvp(
                    "ML-KEM-encapDecap-FIPS203-tr1",
                    "3458d9c7418d450bda9a739453c3d2cfcb420998892d35dde1777ddcf2febbcd",
                ),
            ),
        ],
    ),
    (
        "ml_kem_768_wycheproof.txt",
        ml_kem_wyche,
        [
            (
                "keygen",
                wyche(
                    "mlkem_768_keygen_seed",
                    "fde5abe284396f4cb3c4610b90d680f0b57782e94c3365c97aee59e24881ebe4",
                ),
            ),
            (
                "encaps",
                wyche(
                    "mlkem_768_encaps",
                    "9d4381f94c40853bba430245b94968b7390d9175aacd9f1ae4e250a71c78b713",
                ),
            ),
            (
                "seed-decaps",
                wyche(
                    "mlkem_768",
                    "c59c067ae794c343df575dd90f6f7458f51881b11a22d6e9d8677c8d9ee21e90",
                ),
            ),
            (
                "expanded-decaps",
                wyche(
                    "mlkem_768_semi_expanded_decaps",
                    "e4438ab7d4dd7b6ace7165e45aeed4403082f981f86300c8369f69d3d071060a",
                ),
            ),
        ],
    ),
    (
        "ml_dsa_65_acvp.txt",
        ml_dsa_acvp,
        [
            (
                "keygen",
                acvp(
                    "ML-DSA-keyGen-FIPS204",
                    "d4f2771fcb883f8cb77503b6e10416b0e2d4f7c20f5cd4998fa387a3b8ac9c8c",
                ),
            ),
            (
                "siggen",
                acvp(
                    "ML-DSA-sigGen-FIPS204",
                    "ba88872cab864233a00a440bd8702fc6592ab28c46f556d608c82e36a6b0d3b6",
                ),
            ),
            (
                "siggen-tr1",
                acvp(
                    "ML-DSA-sigGen-FIPS204-tr1",
                    "b2dc5c6a0659c5550385be95a711fbf324e42707dfc9dd7e048c0c322ad5421e",
                ),
            ),
            (
                "sigver",
                acvp(
                    "ML-DSA-sigVer-FIPS204",
                    "4854f7925098fab1a5d934ad9d18c7173588257fded326749977630d5fe9173a",
                ),
            ),
        ],
    ),
    (
        "ml_dsa_65_wycheproof.txt",
        ml_dsa_wyche,
        [
            (
                "sign-seed",
                wyche(
                    "mldsa_65_sign_seed",
                    "e26b2bb9ab8d45ed570ba6828c7e40b6fa3e1545bb8bc2c449c77531760133e0",
                ),
            ),
            (
                "sign-noseed",
                wyche(
                    "mldsa_65_sign_noseed",
                    "a83aa58a50bad259d34e0ad626e7eacd095ee7ae80d9717c4cbe1c765edd7223",
                ),
            ),
            (
                "verify",
                wyche(
                    "mldsa_65_verify",
                    "1ca235f61928421a173a171780beb00264ae9155dc33c52a11e1766cc7979034",
                ),
            ),
        ],
    ),
    (
        "curve25519.txt",
        curves,
        [
            (
                "rfc8032",
                Source(
                    "rfc",
                    "rfc8032.txt",
                    RFC8032_URL,
                    "ed63657ff389301282b169b0abde9b5dd2c7e4d524fdfa5da6ff3094fc93c4c3",
                ),
            ),
            (
                "ed25519",
                wyche(
                    "ed25519",
                    "ea80ffebac085e21cb9d3e903e7fa2b448d96702da5b31f061d0b83b430b74b3",
                ),
            ),
            (
                "x25519",
                wyche(
                    "x25519",
                    "35c3f5231cf25cc640b524d403461deee9e49441d5d915a3a25b2c8ff5adbe7d",
                ),
            ),
        ],
    ),
    (
        "rsa_pss_wycheproof.txt",
        rsa_pss,
        [
            (
                "2048-sha256-salt32",
                wyche(
                    "rsa_pss_2048_sha256_mgf1_32",
                    "7f6efafc160f4816b96cbf1c12188a31051d7e3f001e27505d9edb5f2a0e325c",
                ),
            ),
            (
                "2048-sha384-salt48",
                wyche(
                    "rsa_pss_2048_sha384_mgf1_48",
                    "66d464778b0b2f683a1d1a20e94f77e9472b8cc393b45f423fa08a48e677063c",
                ),
            ),
            (
                "3072-sha256-salt32",
                wyche(
                    "rsa_pss_3072_sha256_mgf1_32",
                    "cca48433e6d1accb57f65b3396c4f4dd93c776467101c3f0948e74c283fd4749",
                ),
            ),
            (
                "4096-sha256-salt32",
                wyche(
                    "rsa_pss_4096_sha256_mgf1_32",
                    "e627cbf5139a01e0a446c4fe15911f6268224fdd3ef4a1eb714b3942b5686410",
                ),
            ),
            (
                "4096-sha384-salt48",
                wyche(
                    "rsa_pss_4096_sha384_mgf1_48",
                    "d632649a7630f7c267eda576714ca11cf0ff068d6622f576b8701f923c112577",
                ),
            ),
            (
                "4096-sha512-salt64",
                wyche(
                    "rsa_pss_4096_sha512_mgf1_64",
                    "c93ceaa56a190c9fd4707441c5c6a75839f108202d88aec891697f9623042547",
                ),
            ),
            (
                "misc",
                wyche(
                    "rsa_pss_misc",
                    "1fac515f67fea8ccbf44ea08fde2de00cd76169f774a54ce2994c9963c31e84f",
                ),
            ),
        ],
    ),
]


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def load(src_dir, source):
    with open(os.path.join(src_dir, source.path), "rb") as f:
        data = f.read()
    if sha256(data) != source.sha256:
        sys.exit("%s: SHA-256 is %s, expected %s" % (source.path, sha256(data), source.sha256))
    return json.loads(data) if source.path.endswith(".json") else data.decode("ascii", "replace")


def convert(src_dir, out_dir):
    manifest = [
        "# SHA-256 of each data file, then its cases per group (T) and the cases that cannot run (S).",
        "# Made by tools/crypto-vectors/convert.py. Do not edit.",
    ]
    for name, function, sources in OUTPUTS:
        out = Out()
        function(out, {key: load(src_dir, s) for key, s in sources})
        data = out.render([s for _, s in sources]).encode("ascii")
        with open(os.path.join(out_dir, name), "wb") as f:
            f.write(data)
        manifest.append("%s  %s" % (sha256(data), name))
        for group, count in collections.Counter(c[0] for c in out.cases).items():
            manifest.append("    T %s %d" % (group, count))
        for (group, reason), count in out.skipped.items():
            manifest.append("    S %s %d %s" % (group, count, reason))
    with open(os.path.join(out_dir, "MANIFEST.txt"), "w", encoding="ascii") as f:
        f.write("\n".join(manifest) + "\n")


def verify(out_dir):
    listed = {}
    with open(os.path.join(out_dir, "MANIFEST.txt"), encoding="ascii") as f:
        for line in f:
            if line[0] not in "# ":
                digest, name = line.split()
                listed[name] = digest
    present = {n for n in os.listdir(out_dir) if n.endswith(".txt") and n != "MANIFEST.txt"}
    bad = sorted(present ^ set(listed))
    for name in sorted(present & set(listed)):
        with open(os.path.join(out_dir, name), "rb") as f:
            if sha256(f.read()) != listed[name]:
                bad.append(name)
    if bad:
        sys.exit("not as listed in MANIFEST.txt: " + ", ".join(bad))
    print("%d files match MANIFEST.txt" % len(listed))


def main(argv):
    if len(argv) == 3 and argv[1] == "--verify":
        verify(argv[2])
    elif len(argv) == 2 and argv[1] == "--list":
        for _, _, sources in OUTPUTS:
            for _, s in sources:
                print(s.path, s.url)
    elif len(argv) == 3:
        convert(argv[1], argv[2])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
