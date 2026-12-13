# Text reading models

The models `arp4` reads the text of pictures with, besides the engine of Windows. They are kept beside the executable in a folder named `ocr` (see `docs/guides/document-structure.md`); `arp4` loads them from there and from nowhere else, and runs them itself: no other library is needed to run them, and nothing is reported to anyone.

| File | What it is | From | License |
|---|---|---|---|
| `PP-OCRv6_small_det.onnx` | Finds the lines of text in a picture | PaddleOCR `PP-OCRv6_small_det`, converted to ONNX by RapidOCR | Apache-2.0 |
| `PP-OCRv6_small_rec.onnx` | Reads a line of text; holds its own list of letters | PaddleOCR `PP-OCRv6_small_rec`, converted to ONNX by RapidOCR | Apache-2.0 |

Unmodified copies: the models are `PP-OCRv6_det_small.onnx` and `PP-OCRv6_rec_small.onnx` as RapidOCR 3.10.0 registers them (`rapidocr/default_models.yaml`, downloaded from `https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv6/`), renamed. They are the artifacts section 6 of `RapidOCR-MODEL_LICENSES.md` lists by the same SHA-256: RapidOCR states they are licensed under Apache-2.0 as their upstream is, and claims no ownership of the weights (`RapidOCR-MODEL_LICENSES.md`, `RapidOCR-LICENSE.txt`). The upstream is https://github.com/PaddlePaddle/PaddleOCR (Apache-2.0, Copyright (c) 2016 PaddlePaddle Authors; no `NOTICE` file); the model cards `PaddlePaddle/PP-OCRv6_small_det_onnx` and `PaddlePaddle/PP-OCRv6_small_rec_onnx` on Hugging Face state `license: apache-2.0` and no further terms. The list of letters inside the reading model is kept in the model itself and carries no license statement of its own.

The small models were chosen over the tiny and the medium ones by the test `native_ocr_reads_most_letters_of_the_pictures`: of the 496 letters drawn in its pictures the tiny read 350, the small 495 and the medium 492, the medium taking four times as long as the small.

Ship the two license files with the models.

SHA-256:

```
090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f  PP-OCRv6_small_det.onnx
6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884  PP-OCRv6_small_rec.onnx
```
