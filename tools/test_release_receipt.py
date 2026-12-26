import copy
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import release_receipt as rr

class ReceiptTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for i, name in enumerate(rr.NAMES):
            (self.root / name).write_bytes(bytes([i+1, 2, 3, 4]))
        self.tools = self.root / "tools.json"
        self.tools.write_text(json.dumps({k: "a"*40 if k=="limine_commit" else "test tool" for k in rr.TOOLS}))
        self.out = self.root / "receipt.json"
        self.info = {"commit": "a"*40, "tree": "b"*40, "tracked_dirty": False,
                     "gitlinks": {k:"c"*40 for k in rr.GITLINKS}}
    def create(self):
        with patch.object(rr, "source_info", return_value=self.info):
            return rr.create(self.root, self.root, self.out, self.tools)
    def test_create_verify_deterministic(self):
        r=self.create();first=self.out.read_bytes()
        rr.verify(self.root,r)
        self.create()
        self.assertEqual(self.out.read_bytes(),first)
    def test_same_size_byte_change(self):
        r=self.create()
        (self.root/rr.NAMES[0]).write_bytes(b"abcd")
        with self.assertRaisesRegex(ValueError,"mismatch"):rr.verify(self.root,r)
    def test_missing_does_not_publish(self):
        (self.root/rr.NAMES[1]).unlink()
        with self.assertRaises(OSError):self.create()
        self.assertFalse(self.out.exists())
    def test_truncate(self):
        r=self.create()
        (self.root/rr.NAMES[1]).write_bytes(b"a")
        with self.assertRaisesRegex(ValueError,"mismatch"):rr.verify(self.root,r)
    def test_symlink_refused(self):
        r=self.create()
        f=self.root/rr.NAMES[0];f.unlink();f.symlink_to(self.root/rr.NAMES[1])
        with self.assertRaises(OSError):rr.verify(self.root,r)
    def test_invalid_metadata(self):
        r=self.create()
        for field,value in (("name","other.iso"),("size_bytes",True),("sha256","bad")):
            q=copy.deepcopy(r);q["artifacts"][0][field]=value
            with self.assertRaises(ValueError):rr.verify(self.root,q)
        q=copy.deepcopy(r);q["artifacts"].append(q["artifacts"][0])
        with self.assertRaises(ValueError):rr.verify(self.root,q)
    def test_duplicate_keys(self):
        self.out.write_text('{"schema":"one","schema":"two"}')
        with self.assertRaisesRegex(ValueError,"duplicate"):rr.load_json(self.out)

if __name__ == "__main__":
    unittest.main()
