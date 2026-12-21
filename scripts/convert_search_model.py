"""Converts the official multilingual-e5-small for llama.cpp. Needed once. See README.md.

  python scripts/convert_search_model.py <llama.cpp source folder> models/e5-source models/multilingual-e5-small-f16.gguf

This model is a plain BERT with the XLM-RoBERTa tokenizer. The official converter knows both, but not together.
Naming it an XLM-RoBERTa model would convert without an error and shift every word position by one.
"""

import sys
from pathlib import Path

source, model, output = map(lambda path: Path(path).resolve(), sys.argv[1:])
sys.path.insert(0, str(source))
import convert_hf_to_gguf  # noqa: E402
from conversion.bert import BertModel  # noqa: E402

BertModel.set_vocab = BertModel._xlmroberta_set_vocab
sys.argv = ["convert", str(model), "--outtype", "f16", "--outfile", str(output)]
convert_hf_to_gguf.main()
