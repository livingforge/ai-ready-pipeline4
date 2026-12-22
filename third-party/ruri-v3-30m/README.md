# Search model

The model `arp4 documents search` finds passages near a query in meaning with, when no passage holds the query's words. It is kept beside the executable in a folder named `search-model` (see `docs/guides/document-search.md`); `arp4` loads it from there and from nowhere else, and runs it itself: no other library is needed to run it, and nothing is reported to anyone.

| File | What it is | From | License |
|---|---|---|---|
| `ruri-v3-30m.onnx` | Gives a text a vector of 256 values | `cl-nagoya/ruri-v3-30m` on Hugging Face, revision `24899e5de370b56d179604a007c0d727bf144504`, exported to ONNX with its weights stored as half floats | Apache-2.0 |
| `tokenizer.json` | Splits a text into the tokens the model reads | The same repository and revision, unchanged | Apache-2.0 |

Ruri v3 is by Hayato Tsukagoshi and Ryohei Sasano (Nagoya University), "Ruri: Japanese General Text Embeddings", https://arxiv.org/abs/2409.07737. The model card states `license: apache-2.0` and no further terms; the repository holds no `NOTICE` file.

The model is a modified copy. `build/ruri_v3_onnx.py` (in the development repository) makes both files: it exports the model to ONNX with sentence-transformers 5.7.0 (optimum 2.1.0, torch 2.12.1, onnx 1.24.0), then stores each of its 62 large weights as half floats, cast back to a float where the model uses it. That halves the file (143,575 KB to 71,890 KB). Of the 36,705,536 values 8,661 change, none by more than 3e-8, and the vectors of the 6,505 texts compared point as before (cosine 0.999999 at least). `arp4` makes the weights floats again when it loads the file.

It was chosen by the measurement `docs/records/development/search-vectors-20261219.md` (in the development repository).

Ship `LICENSE-2.0.txt` with the model.

SHA-256:

```
fd047b790e768e756a8f2923a34405d99e3226ab0c2a7e81c43a9960d84aede0  ruri-v3-30m.onnx
0a94ac9a0a02c067bdef25b72ae9f4ee33f48f552e55988d444f6d25eeb1d062  tokenizer.json
```
