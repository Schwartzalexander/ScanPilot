"""ScanPilot portable worker. JSON in/out; no shell, system dependency discovery, or rasterizing writes."""
import csv
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import time

sys.stdout.reconfigure(encoding="utf-8")
sys.stderr.reconfigure(encoding="utf-8")

MAX_PIXELS = 40_000_000
MAX_TEXT = 32 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def load_pdf(request):
    try:
        import pymupdf
    except ImportError as exc:
        raise ValueError("Bundled Python needs PyMuPDF. Restore the complete ScanPilot portable runtime (including PyMuPDF and its license).") from exc
    path = Path(request["path"])
    require(path.suffix.lower() == ".pdf", "Only PDF files are supported.")
    require(path.stat().st_size <= request["max_pdf_mb"] * 1024 * 1024, "PDF exceeds the configured size limit.")
    with path.open("rb") as stream:
        snapshot = stream.read(request["max_pdf_mb"] * 1024 * 1024 + 1)
    require(len(snapshot) <= request["max_pdf_mb"] * 1024 * 1024, "PDF exceeds the configured size limit.")
    require(snapshot[:1024].lstrip().startswith(b"%PDF-"), "File does not have a PDF header.")
    # Parse a detached snapshot: rendering/OCR must never retain an OS handle
    # that prevents the user editing, moving or deleting the original PDF.
    document = pymupdf.open(stream=snapshot, filetype="pdf")
    require(document.is_pdf, "Input is not a PDF.")
    require(not document.is_encrypted and not document.needs_pass, "Encrypted/password-protected PDFs are unsupported. Export an unencrypted copy first.")
    require(document.xref_get_key(-1, "Encrypt")[0] == "null",
            "Encrypted PDFs, including empty-password encryption, are unsupported. Export an unencrypted copy first.")
    require(0 < len(document) <= request["max_pages"], "PDF page count exceeds the configured limit, or the document is empty.")
    return pymupdf, document


def render(page, scale):
    require(math.isfinite(scale) and 0.1 <= scale <= 9, "Invalid render scale.")
    width, height = page.rect.width * scale, page.rect.height * scale
    require(width > 0 and height > 0 and width * height <= MAX_PIXELS, "Page render exceeds 40 megapixels. Lower OCR DPI/preview zoom or split the oversized document.")
    import pymupdf
    return page.get_pixmap(matrix=pymupdf.Matrix(scale, scale), colorspace=pymupdf.csRGB, alpha=False)


def tsv_lines(tsv, page_number, width, height, pixel_width, pixel_height):
    groups = {}
    for row in csv.DictReader(io.StringIO(tsv), delimiter="\t", quoting=csv.QUOTE_NONE):
        if row.get("level") != "5" or not row.get("text", "").strip():
            continue
        key = tuple(int(row[field]) for field in ("block_num", "par_num", "line_num"))
        left, top, w, h = (int(row[field]) for field in ("left", "top", "width", "height"))
        require(left >= 0 and top >= 0 and w >= 0 and h >= 0, "Tesseract returned invalid geometry.")
        group = groups.setdefault(key, {"words": [], "box": [left, top, left + w, top + h]})
        group["words"].append(row["text"])
        box = group["box"]
        box[:] = [min(box[0], left), min(box[1], top), max(box[2], left + w), max(box[3], top + h)]
    result = []
    for key, group in groups.items():
        box = group["box"]
        result.append({
            "id": "p{}-b{}-p{}-l{}".format(page_number, *key),
            "text": " ".join(group["words"]),
            "bbox": [max(0, min(width, box[0] * width / pixel_width)),
                     max(0, min(height, box[1] * height / pixel_height)),
                     max(0, min(width, box[2] * width / pixel_width)),
                     max(0, min(height, box[3] * height / pixel_height))],
        })
    return result


def ocr(document, request, deadline):
    executable = Path(request["tesseract"])
    languages = request["languages"]
    require(languages and all(re.fullmatch(r"[A-Za-z0-9_]+", item) for item in languages), "Select valid installed OCR languages such as deu and eng.")
    tessdata = executable.parent / "tessdata"
    # An explicit development executable may use its sibling tessdata, never a PATH lookup.
    require(tessdata.is_dir(), "Tesseract tessdata is missing beside the bundled executable. Install the requested language data.")
    for language in languages:
        require((tessdata / (language + ".traineddata")).is_file(), "OCR language {} is missing. Install {}.traineddata into {}.".format(language, language, tessdata))
    pages = []
    text_size = 0
    for index, page in enumerate(document):
        require(time.monotonic() < deadline, "OCR timeout. Increase the process timeout or split this PDF.")
        pixmap = render(page, request["dpi"] / 72)
        png = Path(request["workspace"]) / "page.png"
        pixmap.save(png)
        base = Path(request["workspace"]) / "ocr"
        tsv_path = base.with_suffix(".tsv")
        if tsv_path.exists():
            tsv_path.unlink()
        command = [str(executable), str(png), str(base), "--tessdata-dir", str(tessdata),
                   "-l", "+".join(languages), "--dpi", str(request["dpi"]), "--psm", "3", "tsv"]
        # stderr goes to a bounded regular file, avoiding a pipe deadlock.
        error_path = Path(request["workspace"]) / "tesseract-error.txt"
        with error_path.open("wb") as error:
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=error,
                                       creationflags=0x08000000 if os.name == "nt" else 0)
            try:
                while process.poll() is None:
                    if time.monotonic() >= deadline or error_path.stat().st_size > 65536 or (tsv_path.exists() and tsv_path.stat().st_size > MAX_TEXT):
                        process.kill()
                        process.wait()
                        raise ValueError("Tesseract exceeded its time/output limit. Lower DPI, split the PDF, or increase the timeout.")
                    time.sleep(0.05)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
        if process.returncode:
            detail = error_path.read_bytes()[:4096].decode("utf-8", "replace")
            raise ValueError("Tesseract failed. Check bundled DLLs and OCR languages. " + detail)
        require(tsv_path.is_file() and tsv_path.stat().st_size <= MAX_TEXT, "Missing or oversized Tesseract TSV output.")
        lines = tsv_lines(tsv_path.read_text(encoding="utf-8-sig"), index + 1,
                          page.rect.width, page.rect.height, pixmap.width, pixmap.height)
        original = page.get_text("text")
        text_size += len(original.encode("utf-8")) + sum(len(line["text"].encode("utf-8")) for line in lines)
        require(text_size <= MAX_TEXT, "Document text exceeds 32 MB. Split the document before processing.")
        pages.append({"number": index + 1, "width": page.rect.width, "height": page.rect.height,
                      "original_text": original, "lines": lines})
        del pixmap
        png.unlink(missing_ok=True)
        tsv_path.unlink(missing_ok=True)
    return {"pages": pages}


def extract_text(document, deadline):
    """Read embedded text only: no rendering, OCR, correction, or PDF writes."""
    pages = []
    text_size = 0
    for index, page in enumerate(document):
        require(time.monotonic() < deadline, "PDF text extraction timed out.")
        lines = []
        for block in page.get_text("dict", flags=0, sort=True)["blocks"]:
            for line in block.get("lines", []):
                text = "".join(span["text"] for span in line["spans"]).strip()
                if not text:
                    continue
                text_size += len(text.encode("utf-8"))
                require(text_size <= MAX_TEXT, "Document text exceeds 32 MB. Split the document.")
                box = line["bbox"]
                lines.append({"id": "p{}-l{}".format(index + 1, len(lines) + 1),
                              "text": text,
                              "bbox": [max(0, min(page.rect.width, box[0])),
                                       max(0, min(page.rect.height, box[1])),
                                       max(0, min(page.rect.width, box[2])),
                                       max(0, min(page.rect.height, box[3]))]})
        pages.append({"number": index + 1, "width": page.rect.width, "height": page.rect.height,
                      "original_text": "", "lines": lines})
    require(any(page["lines"] for page in pages),
            "PDF contains no embedded text. Enable OCR in this folder profile for scanned PDFs.")
    return {"pages": pages}


def require_scan_only(document):
    """Deliberately narrow support: scan images plus invisible OCR, no interactive features."""
    require(not document.is_repaired, "Text replacement is unsafe for a repaired/corrupt PDF. Export a clean scanned PDF first.")
    require(document.embfile_count() == 0, "Text replacement does not support attachments. Disable replacement to retain this PDF.")
    dangerous = re.compile(r"/(?:ByteRange|JavaScript|JS|OpenAction|AA|AcroForm|XFA|EmbeddedFiles|RichMedia|Launch|GoToR|GoToE|SubmitForm|ImportData|Rendition|Movie|Sound|URI|Collection|OCProperties|StructTreeRoot|Metadata|PieceInfo|Perms|Encrypt|OutputIntents|AF)\b|/FT\s*/Sig\b|/Type\s*/Sig\b")
    for xref in range(1, document.xref_length()):
        obj = document.xref_object(xref, compressed=False)
        require(not dangerous.search(obj), "Text replacement rejected a signature, active/embedded content, or unsupported PDF feature. Keep replacement disabled for this document; use a plain unsigned scan export if replacement is required.")
    for page in document:
        require(page.rotation == 0, "Text replacement currently supports unrotated scan pages only. Disable replacement; OCR and preview still support rotation.")
        require(not list(page.annots() or []) and not list(page.widgets() or []) and not page.get_links(), "Text replacement cannot safely preserve annotations, forms, or links. Disable replacement for this document.")
        require(not page.get_drawings(), "Text replacement rejected vector content. Disable replacement for digital or mixed/vector PDFs.")
        # get_texttrace reports PDF rendering mode 3 as invisible.
        require(all(span["type"] == 3 for span in page.get_texttrace()), "Text replacement rejected visible digital text. Disable replacement for digital or mixed PDFs.")
        require(bool(page.get_images(full=True)), "Text replacement requires image-only scanned pages with optional invisible OCR; a page contains no scan image.")


def normalize(text):
    return " ".join(text.split())


def rewrite(pymupdf, document, request):
    require_scan_only(document)
    pages = request["pages"]
    require(len(pages) == len(document), "Corrected text does not cover every PDF page.")
    output = Path(request["output"])
    source = Path(request["path"])
    require(output.parent.resolve() == source.parent.resolve() and output.name.startswith(".scanpilot-") and not output.exists(),
            "Rewrite output must be a new same-directory transaction file.")
    before = []
    expected = []
    # PyMuPDF ships the Unicode Droid Sans Fallback font; no Windows/system font required.
    font = pymupdf.Font("cjk")
    seen = set()
    for index, page in enumerate(document):
        supplied = pages[index]
        require(supplied["number"] == index + 1, "Corrected page IDs are missing or out of order.")
        require(abs(page.rect.width - supplied["width"]) < 0.1 and abs(page.rect.height - supplied["height"]) < 0.1,
                "Corrected OCR geometry no longer matches the PDF.")
        before.append(hashlib.sha256(render(page, 1).samples).digest())
        # Remove existing invisible OCR, retaining all image and vector resources.
        page.add_redact_annot(page.rect, fill=False, cross_out=False)
        page.apply_redactions(images=0, graphics=0, text=0)
        page.insert_font(fontname="scanpilot", fontbuffer=font.buffer)
        page_text = []
        for line in supplied["lines"]:
            require(line["id"] and line["id"] not in seen, "Duplicate or missing corrected line ID.")
            seen.add(line["id"])
            text = line["text"]
            require(isinstance(text, str) and not any(ord(character) < 32 or 127 <= ord(character) <= 159 for character in text), "Corrected line text has invalid control characters.")
            box = line["bbox"]
            require(len(box) == 4 and all(isinstance(value, (int, float)) and math.isfinite(value) for value in box),
                    "Invalid corrected line geometry.")
            x0, y0, x1, y1 = box
            require(0 <= x0 <= x1 <= page.rect.width + 0.1 and 0 <= y0 <= y1 <= page.rect.height + 0.1,
                    "Corrected line geometry lies outside its page.")
            if not text.strip():
                continue
            require(x1 > x0 and y1 > y0, "Nonempty corrected line has no usable OCR geometry.")
            width = max(font.text_length(text, fontsize=1), 0.001)
            size = min((x1 - x0) / width, (y1 - y0) / max(font.ascender - font.descender, 1))
            require(size >= 0.1, "Corrected text cannot be aligned to its OCR box. Review correction or disable replacement.")
            baseline = min(y1, y0 + size * font.ascender)
            page.insert_text((x0, baseline), text, fontsize=size, fontname="scanpilot", render_mode=3, overlay=True)
            page_text.append(text)
        expected.append(normalize(" ".join(page_text)))
    try:
        document.save(output, garbage=4, deflate=True, encryption=pymupdf.PDF_ENCRYPT_NONE)
        require(output.stat().st_size <= request["max_pdf_mb"] * 1024 * 1024 + 32 * 1024 * 1024,
                "Rewritten PDF exceeds the configured PDF size limit plus 32 MB font allowance; original retained.")
        with pymupdf.open(output) as verified:
            require(len(verified) == len(document), "Rewritten page count changed; original retained.")
            for index, page in enumerate(verified):
                require(page.rotation == document[index].rotation and page.rect == document[index].rect, "Rewritten page geometry changed; original retained.")
                require(hashlib.sha256(render(page, 1).samples).digest() == before[index],
                        "Rewritten appearance differs; original retained.")
                require(normalize(page.get_text("text", sort=False)) == expected[index],
                        "Rewritten searchable text is not exactly the corrected text. Original retained. This font/layout is unsupported; disable replacement.")
            require(verified.get_toc() == document.get_toc(), "Bookmarks changed; original retained.")
        return {}
    except BaseException:
        output.unlink(missing_ok=True)
        raise


def main():
    require(len(sys.argv) == 2, "Expected a JSON request file.")
    request_path = Path(sys.argv[1])
    require(request_path.stat().st_size <= 64 * 1024 * 1024, "Oversized worker request.")
    request = json.loads(request_path.read_text(encoding="utf-8"))
    deadline = time.monotonic() + request["timeout_seconds"]
    pymupdf, document = load_pdf(request)
    try:
        operation = request["operation"]
        if operation == "ocr":
            result = ocr(document, request, deadline)
        elif operation == "extract_text":
            result = extract_text(document, deadline)
        elif operation == "preview":
            require(1 <= request["page"] <= len(document), "Preview page is outside the document.")
            result = {"png_hex": render(document[request["page"] - 1], request["zoom"]).tobytes("png").hex()}
        elif operation == "rewrite":
            result = rewrite(pymupdf, document, request)
        else:
            raise ValueError("Unknown PDF operation.")
        print(json.dumps({"ok": True, **result}, ensure_ascii=False))
    finally:
        document.close()


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(json.dumps({"ok": False, "error": str(error)}, ensure_ascii=False))
        sys.exit(1)
