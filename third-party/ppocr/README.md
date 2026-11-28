# Text reading models

The models `arp4` reads the text of pictures with, besides the engine of Windows. They are kept beside the executable in a folder named `ocr` (see `docs/guides/document-structure.md`); `arp4` loads them from there and from nowhere else, and runs them itself: no other library is needed to run them, and nothing is reported to anyone.

| File | What it is | From | License |
|---|---|---|---|
| `PP-OCRv5_mobile_det.onnx` | Finds the lines of text in a picture | PaddleOCR `PP-OCRv5_mobile_det`, converted to ONNX by RapidOCR | Apache-2.0 |
| `PP-OCRv5_mobile_rec.onnx` | Reads a line of text; holds its own list of letters | PaddleOCR `PP-OCRv5_mobile_rec`, converted to ONNX by RapidOCR | Apache-2.0 |

Unmodified copies: the models are `ch_PP-OCRv5_det_mobile.onnx` and `ch_PP-OCRv5_rec_mobile.onnx` as the package `rapidocr` 3.10.0 downloads them, renamed. RapidOCR states that every model it registers is licensed under Apache-2.0 as its upstream is, and claims no ownership of the weights: `RapidOCR-MODEL_LICENSES.md`, `RapidOCR-LICENSE.txt`. The upstream is https://github.com/PaddlePaddle/PaddleOCR (Apache-2.0, Copyright (c) 2016 PaddlePaddle Authors); its model cards state `license: apache-2.0`. The list of letters inside the reading model is `ppocr/utils/dict/ppocrv5_dict.txt` of that repository, which carries no license statement of its own.

Ship the two license files with the models.

SHA-256:

```
4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae  PP-OCRv5_mobile_det.onnx
5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5  PP-OCRv5_mobile_rec.onnx
```
