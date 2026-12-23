"""Regenerate the static graph with openvino==2025.4.1 and numpy.

The same weights.inc feeds both executors. Verify serialization order before
embedding the graph. This script is for graph revisions only, never installation.
"""
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np
import openvino as ov
from openvino import opset13 as op

root = Path(__file__).resolve().parent
weights = np.fromstring((root / 'weights.inc').read_text().strip().rstrip(','), sep=',', dtype=np.float32)
x = op.parameter([64, 16], dtype=np.float32, name='features')
hidden = op.relu(op.add(op.matmul(x, weights[:256].reshape(16, 16), False, True), weights[256:272]))
score = op.sigmoid(op.add(op.matmul(hidden, weights[272:288].reshape(1, 16), False, True), weights[288:]))
with TemporaryDirectory() as tmp:
    graph = Path(tmp) / 'field.xml'
    ov.serialize(ov.Model([score], [x], 'HeaderRank'), graph)
    assert graph.with_suffix('.bin').read_bytes() == weights.tobytes()
    (root / 'field.xml').write_bytes(graph.read_bytes())
