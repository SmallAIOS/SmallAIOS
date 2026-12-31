# Origin and licences of the test data

The files here are test data only. No product build contains them. They are a
selection of published test vectors in another format, made by
`tools/crypto-vectors/convert.py`. The head of each file names its sources with
their SHA-256. `MANIFEST.txt` has the hash of each file and the number of cases.

| Source | Version | Taken on | Licence |
|---|---|---|---|
| [NIST ACVP-Server](https://github.com/usnistgov/ACVP-Server) | commit `3adf0837732eab0f801b387692b2db2166687208` of 2026-12-21 | 2026-12-30 | NIST notice below |
| [Wycheproof](https://github.com/C2SP/wycheproof) | commit `cb2308fa39a7451e03405ef4796d62dc9924d82d` of 2026-12-14 | 2026-12-30 | Apache-2.0, as this repository (`LICENSE`) |
| [RFC 8032](https://www.rfc-editor.org/rfc/rfc8032.txt), section 7.1 | January 2017 | 2026-12-30 | IETF Trust Legal Provisions |

To make the files again:

```bash
tools/crypto-vectors/fetch.sh /tmp/vectors
python3 -I tools/crypto-vectors/convert.py /tmp/vectors security/testdata/crypto
```

The HashML-DSA cases hold the encoded message `M'` of FIPS 204, algorithm 4, in
place of the message, its hash function and its context. The script computes it
with `hashlib` of Python.

What was left out, and why, is in the `S` lines of `MANIFEST.txt`. Two kinds of
Wycheproof files for RSA-PSS were not taken at all, because our interface has
neither: keys that carry PSS parameters (`*_params_test.json`), and other
hashes or salt lengths (SHA-1, SHA-512/224, SHA-512/256, SHAKE, salt 0 or 20).

## NIST notice

The National Institute of Standards and Technology is the source of the ACVP
vectors. SmallAIOS changed them on 2026-12-30 and 2026-12-31: selection and format,
and the message of the HashML-DSA cases as described above.

> NIST-developed software is provided by NIST as a public service. You may use, copy, and distribute copies of the software in any medium, provided that you keep intact this entire notice. You may improve, modify, and create derivative works of the software or any portion of the software, and you may copy and distribute such modifications or works. Modified works should carry a notice stating that you changed the software and should note the date and nature of any such change. Please explicitly acknowledge the National Institute of Standards and Technology as the source of the software.
>
> NIST-developed software is expressly provided "AS IS." NIST MAKES NO WARRANTY OF ANY KIND, EXPRESS, IMPLIED, IN FACT, OR ARISING BY OPERATION OF LAW, INCLUDING, WITHOUT LIMITATION, THE IMPLIED WARRANTY OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NON-INFRINGEMENT, AND DATA ACCURACY. NIST NEITHER REPRESENTS NOR WARRANTS THAT THE OPERATION OF THE SOFTWARE WILL BE UNINTERRUPTED OR ERROR-FREE, OR THAT ANY DEFECTS WILL BE CORRECTED. NIST DOES NOT WARRANT OR MAKE ANY REPRESENTATIONS REGARDING THE USE OF THE SOFTWARE OR THE RESULTS THEREOF, INCLUDING BUT NOT LIMITED TO THE CORRECTNESS, ACCURACY, RELIABILITY, OR USEFULNESS OF THE SOFTWARE.
>
> You are solely responsible for determining the appropriateness of using and distributing the software and you assume all risks associated with its use, including but not limited to the risks and costs of program errors, compliance with applicable laws, damage to or loss of data, programs or equipment, and the unavailability or interruption of operation. This software is not intended to be used in any situation where a failure could cause risk of injury or damage to property. The software developed by NIST employees is not subject to copyright protection within the United States.
