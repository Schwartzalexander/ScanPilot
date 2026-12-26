"""Generate a scanned German test invoice, never a personal document."""
import sys
from pathlib import Path
import pymupdf


def create(output, dense=False):
    output = Path(output)
    if output.exists():
        raise FileExistsError("Refusing to overwrite an existing fixture")
    output.parent.mkdir(parents=True, exist_ok=True)
    digital = pymupdf.open()
    page = digital.new_page(width=595, height=842)
    lines = [
        ("Allianz - SYNTHETISCHER TESTBELEG", 19),
        ("Datum: 25.12.2026", 14),
        ("Kfz-Versicherung Tesla Model 3", 17),
        ("Beitragsrechnung fuer das Jahr 2027", 15),
        ("Vertragsnummer: TEST-123456", 14),
        ("Rechnungsbetrag: 123,45 EUR", 14),
        ("Dieses Dokument wurde nur fuer Softwaretests erstellt.", 12),
        ("Keine echte Rechnung. Keine personenbezogenen Daten.", 12),
    ]
    y = 90
    for text, size in lines:
        page.insert_text((55, y), text, fontsize=size)
        y += 42
    if dense:
        for number in range(1, 37):
            page.insert_text(
                (55, 418 + number * 9.5),
                f"Testposition {number:02}: Vollstaendige Dokumentzeile fuer die OCR-Pruefung.",
                fontsize=8,
            )
    image = page.get_pixmap(matrix=pymupdf.Matrix(2, 2), alpha=False)
    scanned = pymupdf.open()
    target = scanned.new_page(width=595, height=842)
    target.insert_image(target.rect, stream=image.tobytes("png"))
    target.insert_text((55, 180), "FAULTY OLD OCR 1999-01-01 Amount 9999.99", render_mode=3)
    scanned.set_metadata({"title": "ScanPilot synthetic OCR fixture"})
    scanned.save(output)
    scanned.close()
    digital.close()
    return output


if __name__ == "__main__":
    print(create(sys.argv[1], "--dense" in sys.argv[2:]))
