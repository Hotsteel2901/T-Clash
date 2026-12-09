# SPDX-License-Identifier: AGPL-3.0-or-later
import gzip
import hashlib
from pathlib import Path
import tempfile
import unittest
import zipfile

import bundle


class ArchiveTests(unittest.TestCase):
    def test_checked_extraction_and_no_overwrite_on_bad_hash(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            raw, data = folder / "core", b"demo"
            digest = hashlib.sha256(data).hexdigest()
            for ext in ["zip", "gz"]:
                source = folder / ("asset." + ext)
                if ext == "zip":
                    with zipfile.ZipFile(source, "w") as z:
                        z.writestr("mihomo-example.exe", data)
                else:
                    source.write_bytes(gzip.compress(data))
                bundle.unpack(source, raw, digest)
                self.assertEqual(raw.read_bytes(), data)
                raw.write_bytes(b"preserved")
                with self.assertRaises(ValueError):
                    bundle.unpack(source, raw, "0" * 64)
                self.assertEqual(raw.read_bytes(), b"preserved")

    def test_zip_with_path_is_rejected(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            source = folder / "asset.zip"
            with zipfile.ZipFile(source, "w") as z:
                z.writestr("../escape.exe", b"demo")
            with self.assertRaises(ValueError):
                bundle.unpack(source, folder / "core", "")
            self.assertFalse((folder / "core").exists())
