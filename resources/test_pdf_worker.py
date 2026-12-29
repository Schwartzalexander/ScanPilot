"""Synthetic-only runtime checks. Run resources/python/python.exe -I resources/test_pdf_worker.py.

Requires the bundled PyMuPDF runtime; OCR checks additionally require bundled Tesseract/eng.
No personal files, external installs, or permanent fixtures are used.
"""
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import time

import pymupdf

RESOURCES = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("pdf_worker", RESOURCES / "pdf_worker.py")
WORKER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(WORKER)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def make_scan(path, rotation=0):
    with pymupdf.open() as visible:
        page = visible.new_page(width=400, height=200)
        page.insert_text((20, 70), "Invoice 789 EUR", fontsize=24)
        image = page.get_pixmap(matrix=pymupdf.Matrix(3, 3)).tobytes("png")
    with pymupdf.open() as document:
        page = document.new_page(width=400, height=200)
        page.insert_image(page.rect, stream=image)
        page.insert_text((20, 70), "Wrong old OCR 123", fontsize=20, render_mode=3)
        page.set_rotation(rotation)
        document.set_toc([[1, "Synthetic invoice", 1]])
        document.save(path)


class WorkerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="scanpilot-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.source = self.root / "scan.pdf"
        make_scan(self.source)
        self.request = {
            "path": str(self.source), "workspace": str(self.root),
            "tesseract": str(RESOURCES / "tesseract" / "tesseract.exe"),
            "max_pdf_mb": 10, "max_pages": 10, "dpi": 200,
            "languages": ["eng"], "timeout_seconds": 60,
        }

    def invoke(self, operation, **extra):
        request = {**self.request, "operation": operation, **extra}
        request_path = self.root / "request.json"
        request_path.write_text(json.dumps(request), encoding="utf-8")
        result = subprocess.run(
            [sys.executable, "-I", str(RESOURCES / "pdf_worker.py"), str(request_path)],
            capture_output=True, timeout=70,
        )
        self.assertLess(len(result.stdout), 64 * 1024 * 1024)
        value = json.loads(result.stdout.decode("utf-8"))
        self.assertEqual(value["ok"], result.returncode == 0, result.stderr.decode("utf-8", "replace"))
        return value

    def corrected(self, text="Invoice 789 EUR"):
        return [{
            "number": 1, "width": 400, "height": 200,
            "original_text": "Wrong old OCR 123",
            "lines": [{"id": "p1-b1-p1-l1", "text": text, "bbox": [20, 40, 350, 80]}],
        }]

    def test_loaded_pdf_does_not_lock_source(self):
        _, document = WORKER.load_pdf(self.request)
        try:
            self.source.write_bytes(b"externally edited")
            self.source.unlink()
            self.assertGreater(len(document[0].get_pixmap().samples), 0)
        finally:
            document.close()

    def test_digital_extraction_preserves_bytes_and_needs_no_tesseract(self):
        digital = self.root / "charging.pdf"
        with pymupdf.open() as document:
            page = document.new_page()
            page.insert_text((30, 50), "Invoice date: 2026-12-29")
            page.insert_text((30, 70), "Charging operator: Example Energy")
            page.insert_text((30, 90), "Total 42.50 EUR - 0.49 EUR/kWh")
            document.new_page()  # Empty pages retain sequential identity.
            document.save(digital)
        original = digest(digital)
        self.request["path"] = str(digital)
        result = self.invoke("extract_text", tesseract=str(self.root / "nonexistent.exe"))
        self.assertTrue(result["ok"], result)
        self.assertEqual(len(result["pages"]), 2)
        text = "\n".join(line["text"] for line in result["pages"][0]["lines"])
        self.assertIn("42.50 EUR", text)
        self.assertIn("0.49 EUR/kWh", text)
        self.assertEqual(result["pages"][1]["number"], 2)
        self.assertEqual(result["pages"][1]["lines"], [])
        self.assertEqual(digest(digital), original)
        with pymupdf.open(digital) as document:
            with mock.patch.object(WORKER, "render", side_effect=AssertionError("Must not render")), \
                 mock.patch.object(WORKER.subprocess, "Popen", side_effect=AssertionError("Must not OCR")):
                self.assertEqual(WORKER.extract_text(document, time.monotonic() + 10)["pages"], result["pages"])

    def test_digital_extraction_empty_text_is_explicit_error_not_ocr_fallback(self):
        empty = self.root / "no-text.pdf"
        with pymupdf.open() as document:
            document.new_page()
            document.save(empty)
        self.request["path"] = str(empty)
        original = digest(empty)
        result = self.invoke("extract_text", tesseract=str(self.root / "nonexistent.exe"))
        self.assertFalse(result["ok"])
        self.assertIn("Enable OCR", result["error"])
        self.assertEqual(digest(empty), original)

    def test_preview_png_and_fresh_ocr(self):
        preview = self.invoke("preview", page=1, zoom=1.0)
        self.assertTrue(preview["ok"], preview)
        self.assertTrue(bytes.fromhex(preview["png_hex"]).startswith(b"\x89PNG\r\n\x1a\n"))
        if not Path(self.request["tesseract"]).is_file():
            self.skipTest("Bundled Tesseract is not present; preview passed")
        result = self.invoke("ocr")
        self.assertTrue(result["ok"], result)
        page = result["pages"][0]
        self.assertIn("Wrong old OCR 123", page["original_text"])
        text = " ".join(line["text"] for line in page["lines"])
        self.assertIn("789", text)
        self.assertNotIn("Wrong old OCR", text)
        ids = [line["id"] for line in page["lines"]]
        self.assertEqual(len(ids), len(set(ids)))
        repeated = self.invoke("ocr")
        self.assertEqual(ids, [line["id"] for line in repeated["pages"][0]["lines"]])
        for line in page["lines"]:
            x0, y0, x1, y1 = line["bbox"]
            self.assertTrue(0 <= x0 <= x1 <= page["width"])
            self.assertTrue(0 <= y0 <= y1 <= page["height"])

    def test_authoritative_unicode_rewrite_preserves_pixels_and_bookmarks(self):
        output = self.root / ".scanpilot-rewritten.pdf"
        original_hash = digest(self.source)
        with pymupdf.open(self.source) as original:
            pixels = original[0].get_pixmap().samples
            toc = original.get_toc()
        result = self.invoke("rewrite", output=str(output), pages=self.corrected("Überweisung 789 EUR"))
        self.assertTrue(result["ok"], result)
        self.assertEqual(digest(self.source), original_hash)
        with pymupdf.open(output) as rewritten:
            self.assertEqual(rewritten[0].get_pixmap().samples, pixels)
            self.assertEqual(rewritten.get_toc(), toc)
            self.assertEqual(WORKER.normalize(rewritten[0].get_text()), "Überweisung 789 EUR")
            self.assertNotIn("123", rewritten[0].get_text())
            self.assertTrue(all(span["type"] == 3 for span in rewritten[0].get_texttrace()))

    def test_signature_protection_retains_original(self):
        signed = self.root / "signed.pdf"
        with pymupdf.open(self.source) as document:
            xref = document.get_new_xref()
            document.update_object(xref, "<< /Type /Sig /Filter /Adobe.PPKLite /ByteRange [0 1 2 3] /Contents <0000> >>")
            document.xref_set_key(document.pdf_catalog(), "Perms", f"<< /DocMDP {xref} 0 R >>")
            document.save(signed)
        self.request["path"] = str(signed)
        before = digest(signed)
        output = self.root / ".scanpilot-signed.pdf"
        result = self.invoke("rewrite", output=str(output), pages=self.corrected())
        self.assertFalse(result["ok"])
        self.assertIn("signature", result["error"])
        self.assertEqual(digest(signed), before)
        self.assertFalse(output.exists())

    def test_visible_text_and_vectors_rejected_without_change(self):
        for feature in ["visible_text", "vector", "annotation", "attachment"]:
            with self.subTest(feature=feature):
                source = self.root / f"{feature}.pdf"
                with pymupdf.open(self.source) as document:
                    if feature == "visible_text":
                        document[0].insert_text((20, 150), "Visible digital text")
                    elif feature == "vector":
                        document[0].draw_line((20, 150), (350, 150))
                    elif feature == "annotation":
                        document[0].add_text_annot((20, 150), "Keep this annotation")
                    else:
                        document.embfile_add("example.txt", b"Keep this attachment")
                    document.save(source)
                self.request["path"] = str(source)
                before = digest(source)
                output = self.root / f".scanpilot-{feature}.pdf"
                result = self.invoke("rewrite", output=str(output), pages=self.corrected())
                self.assertFalse(result["ok"], feature)
                self.assertEqual(digest(source), before)
                self.assertFalse(output.exists())

    def test_rotated_preview_and_rewrite_rejection(self):
        rotated = self.root / "rotated.pdf"
        make_scan(rotated, rotation=90)
        self.request["path"] = str(rotated)
        before = digest(rotated)
        result = self.invoke("preview", page=1, zoom=1.0)
        self.assertTrue(result["ok"], result)
        result = self.invoke("rewrite", output=str(self.root / ".scanpilot-rotated.pdf"), pages=self.corrected())
        self.assertFalse(result["ok"])
        self.assertIn("unrotated", result["error"])
        self.assertEqual(digest(rotated), before)

    def test_size_page_and_render_limits(self):
        self.request["max_pdf_mb"] = 0
        self.assertFalse(self.invoke("preview", page=1, zoom=1)["ok"])
        self.request["max_pdf_mb"] = 10
        self.request["max_pages"] = 0
        self.assertFalse(self.invoke("preview", page=1, zoom=1)["ok"])
        self.request["max_pages"] = 10
        self.assertFalse(self.invoke("preview", page=2, zoom=1)["ok"])
        self.assertFalse(self.invoke("preview", page=1, zoom=100)["ok"])

    def test_empty_password_encryption_is_rejected(self):
        encrypted = self.root / "encrypted.pdf"
        with pymupdf.open(self.source) as document:
            document.save(encrypted, encryption=pymupdf.PDF_ENCRYPT_AES_256,
                          owner_pw="synthetic-owner", user_pw="")
        self.request["path"] = str(encrypted)
        result = self.invoke("preview", page=1, zoom=1)
        self.assertFalse(result["ok"])
        self.assertIn("ncrypted", result["error"])

    def test_geometry_failure_leaves_original_and_no_output(self):
        output = self.root / ".scanpilot-invalid.pdf"
        before = digest(self.source)
        pages = self.corrected()
        pages[0]["lines"][0]["bbox"] = [-100, 0, 100, 20]
        result = self.invoke("rewrite", output=str(output), pages=pages)
        self.assertFalse(result["ok"])
        self.assertEqual(digest(self.source), before)
        self.assertFalse(output.exists())

    def test_tsv_grouping_has_stable_page_ids_and_geometry(self):
        tsv = (
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n"
            "5\t1\t2\t1\t3\t1\t10\t20\t20\t10\t90\tInvoice\n"
            "5\t1\t2\t1\t3\t2\t35\t20\t10\t10\t90\t789\n"
        )
        lines = WORKER.tsv_lines(tsv, 7, 100, 200, 200, 400)
        self.assertEqual(lines, [{"id": "p7-b2-p1-l3", "text": "Invoice 789", "bbox": [5, 10, 22.5, 15]}])


if __name__ == "__main__":
    unittest.main(verbosity=2)
