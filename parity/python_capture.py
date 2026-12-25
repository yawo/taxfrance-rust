#!/usr/bin/env python3
"""Produce a Python parity capture from the *real* current pipeline code.

This driver runs `download_and_processing/files_processing.py` extraction and
chunking code paths against the pinned golden fixtures and emits a normalized
capture JSON consumable by `frenchadmin eval parity`. It is the differential
oracle required by 04-specs/parity-evaluation.md.

Heavy runtime dependencies that are irrelevant to parser parity (torch,
sentence-transformers, PostgreSQL, the embedding models) are stubbed before
import; every stub is listed in the capture metadata. Chunking runs with the
baseline's built-in `length_function="len"` (character counting) so captures
are deterministic without model downloads; the effective chunk constants are
recorded in the capture and compared as declared inputs.

No user facts, queries or private sessions are ever passed here: the capture
covers public corpus fixtures only.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.machinery
import json
import re
import sys
import types
from datetime import datetime
from pathlib import Path

CAPTURE_SCHEMA_VERSION = 1
CHUNKER_VERSION = "python-langchain-recursive-legal-v1"


def install_stubs() -> list[str]:
    """Stub import-time-only heavy dependencies. Returns the stub list."""
    stubbed = []

    def stub(name: str, **attrs):
        module = types.ModuleType(name)
        module.__spec__ = importlib.machinery.ModuleSpec(name, None)
        module.__path__ = []
        for key, value in attrs.items():
            setattr(module, key, value)
        sys.modules[name] = module
        stubbed.append(name)

    stub(
        "torch",
        cuda=types.SimpleNamespace(
            empty_cache=lambda: None, is_available=lambda: False
        ),
        __version__="0.0.0-stub",
    )

    class AutoTokenizer:  # noqa: D401 - stub
        pass

    stub("transformers", AutoTokenizer=AutoTokenizer)

    class SentenceTransformer:  # noqa: D401 - stub
        pass

    stub("sentence_transformers", SentenceTransformer=SentenceTransformer)
    stub("psycopg2", connect=lambda *args, **kwargs: None)

    import langchain_text_splitters  # real installed splitter

    stub("langchain")
    splitter = types.ModuleType("langchain.text_splitter")
    splitter.__spec__ = importlib.machinery.ModuleSpec("langchain.text_splitter", None)
    splitter.RecursiveCharacterTextSplitter = (
        langchain_text_splitters.RecursiveCharacterTextSplitter
    )
    sys.modules["langchain.text_splitter"] = splitter
    stubbed.append("langchain.text_splitter (real langchain_text_splitters)")

    stub(
        "database",
        **{
            name: (lambda *args, **kwargs: None)
            for name in [
                "insert_data",
                "refresh_table",
                "remove_data",
                "upsert_bofip_node",
                "upsert_jade_node",
                "upsert_legi_node",
            ]
        },
    )
    return stubbed


def import_files_processing(repo_root: Path):
    sys.path.insert(0, str(repo_root))
    sys.path.insert(0, str(repo_root / "download_and_processing"))
    import files_processing  # noqa: PLC0415 - deferred on purpose

    # Embeddings are out of parser-parity scope; chunking stays real.
    files_processing._embed_texts = (  # noqa: SLF001
        lambda chunk_texts, model, telemetry=None: [[0.0]] * len(chunk_texts)
    )
    return files_processing


def read_pipeline_version(repo_root: Path) -> str:
    version_file = repo_root / "crossreference" / "_version.py"
    match = re.search(
        r'^PIPELINE_VERSION\s*=\s*"([^"]+)"',
        version_file.read_text(encoding="utf-8"),
        re.MULTILINE,
    )
    return match.group(1) if match else "unversioned"


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def parse_date_or_none(value):
    if not value:
        return None
    try:
        return datetime.strptime(str(value), "%Y-%m-%d").strftime("%Y-%m-%d")
    except ValueError:
        return None


def find_chunk_offsets(
    source_text: str, chunk_text: str, cursor: int
) -> tuple[int | None, int | None, int]:
    char_start = source_text.find(chunk_text, cursor)
    if char_start < 0:
        char_start = source_text.find(chunk_text)
    if char_start < 0:
        return None, None, cursor
    char_end = char_start + len(chunk_text)
    byte_start = len(source_text[:char_start].encode("utf-8"))
    byte_end = len(source_text[:char_end].encode("utf-8"))
    return byte_start, byte_end, char_start + 1


def make_chunk_records(
    *,
    text_content: str,
    base_chunks: list[str],
    rows: list[tuple],
    context_corpus: str,
) -> list[dict]:
    records = []
    cursor = 0
    for index, base_text in enumerate(base_chunks):
        if index >= len(rows):
            raise RuntimeError(
                f"python produced fewer rows ({len(rows)}) than chunks ({len(base_chunks)})"
            )
        row = rows[index]
        if context_corpus == "legi":
            chunk_id, chunk_index, xxh64, enriched = (
                row[0],
                row[2],
                row[3],
                row[17],
            )
        elif context_corpus == "jade":
            chunk_id, chunk_index, xxh64, enriched = (
                row[0],
                row[2],
                row[3],
                row[12],
            )
        else:
            chunk_id, chunk_index, xxh64, enriched = (
                row[0],
                row[2],
                row[3],
                row[14],
            )
        if not enriched.endswith(base_text):
            raise RuntimeError(
                f"row {index} chunk_text does not end with base chunk text"
            )
        prefix = enriched[: len(enriched) - len(base_text)]
        if prefix.endswith("\n"):
            prefix = prefix[:-1]
        byte_start, byte_end, cursor = find_chunk_offsets(text_content, base_text, cursor)
        records.append(
            {
                "ordinal": chunk_index,
                "unit_kind": "legacy_text",
                "unit_ordinal": 1,
                "chunk_id": chunk_id,
                "text": base_text,
                "embedding_text": enriched,
                "context_prefix": prefix,
                "legacy_xxh64_seed_2025": xxh64,
                "content_digest": None,
                "text_sha256": sha256_hex(base_text.encode("utf-8")),
                "byte_start": byte_start,
                "byte_end": byte_end,
                "char_length": len(base_text),
                "token_count": len(base_text),
            }
        )
    return records


def unit_descriptor(text_content: str) -> list[dict]:
    return [
        {
            "unit_kind": "legacy_text",
            "ordinal": 1,
            "text": text_content,
            "title_context": None,
            "source_element_path": "legacy_text",
            "normalizer_version": "python-files-processing-legacy",
        }
    ]


def capture_legi_or_jade(files_processing, member: dict) -> dict:
    import xml.etree.ElementTree as ET

    xml_bytes = Path(member["file"]).read_bytes()
    root = ET.fromstring(xml_bytes)
    file_name = Path(member["file"]).name

    recorded_calls = []
    real_make_chunks = files_processing._original_make_chunks

    def recording_make_chunks(
        text: str,
        chunk_size: int = 7500,
        chunk_overlap: int = 500,
        length_function="len",
    ):
        chunks = real_make_chunks(
            text=text,
            chunk_size=chunk_size,
            chunk_overlap=chunk_overlap,
            length_function=length_function,
        )
        recorded_calls.append(
            {
                "text": text,
                "chunks": list(chunks),
                "chunk_size": chunk_size,
                "chunk_overlap": chunk_overlap,
                "length_function": (
                    length_function
                    if isinstance(length_function, str)
                    else getattr(length_function, "__name__", "callable")
                ),
            }
        )
        return chunks

    files_processing.make_chunks = recording_make_chunks
    try:
        payload = files_processing._process_dila_xml_content(  # noqa: SLF001
            root=root,
            file_name=file_name,
            model="len",
            persist=False,
            telemetry=None,
        )
    finally:
        files_processing.make_chunks = files_processing._original_make_chunks

    rows = payload["data_to_insert"]
    if not rows:
        raise RuntimeError(f"python produced no rows for {file_name}")
    if len(recorded_calls) != 1:
        raise RuntimeError(
            f"expected one make_chunks call for {file_name}, got {len(recorded_calls)}"
        )
    call = recorded_calls[0]
    text_content = call["text"]
    base_chunks = call["chunks"]
    if len(base_chunks) != len(rows):
        raise RuntimeError(
            f"chunk count mismatch for {file_name}: {len(base_chunks)} vs {len(rows)}"
        )

    corpus = "legi" if payload["table_name"] == "legi" else "jade"
    first = rows[0]
    if corpus == "legi":
        # (chunk_id, cid, index, xxh64, nature, category, ministry, status,
        #  title, full_title, subtitles, number, start, end, nota, links,
        #  text, chunk_text)
        fields = {
            "doc_id": first[1],
            "nature": first[4],
            "category": first[5],
            "ministry": first[6],
            "status": first[7],
            "title": first[8],
            "full_title": first[9],
            "subtitles": first[10],
            "number": first[11],
            "start_date": first[12],
            "end_date": first[13],
            "nota": first[14],
            "links": json.loads(first[15]),
        }
        version = {
            "valid_from": parse_date_or_none(first[12]),
            "valid_to": parse_date_or_none(first[13]),
            "status": first[7],
        }
        retention = "deleted-after-processing"
    else:
        # (chunk_id, cid, index, xxh64, nature, solution, title, number,
        #  decision_date, jurisdiction, formation, text, chunk_text)
        fields = {
            "doc_id": first[1],
            "nature": first[4],
            "solution": first[5],
            "title": first[6],
            "number": first[7],
            "decision_date": first[8],
            "jurisdiction": first[9],
            "formation": first[10],
        }
        version = {
            "valid_from": None,
            "valid_to": None,
            "publication_date": parse_date_or_none(first[8]),
            "status": first[5] if first[5] else "UNKNOWN",
        }
        retention = "deleted-after-processing"

    chunks = make_chunk_records(
        text_content=text_content,
        base_chunks=base_chunks,
        rows=rows,
        context_corpus=corpus,
    )
    return {
        "corpus": corpus,
        "source_path": member["source_path"],
        "source_id": first[1],
        "fields": fields,
        "version": version,
        "units": unit_descriptor(text_content),
        "chunks": chunks,
        "warnings": [],
        "artifact": {
            "artifact_id": None,
            "sha256": sha256_hex(xml_bytes),
            "byte_length": len(xml_bytes),
            "retention": retention,
            "member_digest": None,
        },
    }


def capture_bofip(files_processing, member: dict) -> dict:
    xml_bytes = Path(member["file"]).read_bytes()
    html_bytes = Path(member["html"]).read_bytes()

    recorded_calls = []
    real_make_chunks = files_processing._original_make_chunks

    def recording_make_chunks(
        text: str,
        chunk_size: int = 7500,
        chunk_overlap: int = 500,
        length_function="len",
    ):
        chunks = real_make_chunks(
            text=text,
            chunk_size=chunk_size,
            chunk_overlap=chunk_overlap,
            length_function=length_function,
        )
        recorded_calls.append(
            {
                "text": text,
                "chunks": list(chunks),
                "chunk_size": chunk_size,
                "chunk_overlap": chunk_overlap,
                "length_function": (
                    length_function
                    if isinstance(length_function, str)
                    else getattr(length_function, "__name__", "callable")
                ),
            }
        )
        return chunks

    files_processing.make_chunks = recording_make_chunks
    try:
        rows = files_processing._process_bofip_document(  # noqa: SLF001
            xml_content=xml_bytes,
            html_content=html_bytes,
            file_path=member["source_path"],
            model="len",
            telemetry=None,
        )
    finally:
        files_processing.make_chunks = files_processing._original_make_chunks

    if not rows:
        raise RuntimeError(f"python produced no rows for {member['file']}")
    if len(recorded_calls) != 1:
        raise RuntimeError(
            f"expected one make_chunks call for {member['file']}, got {len(recorded_calls)}"
        )
    call = recorded_calls[0]
    text_content = call["text"]
    base_chunks = call["chunks"]
    if len(base_chunks) != len(rows):
        raise RuntimeError(
            f"chunk count mismatch for {member['file']}: {len(base_chunks)} vs {len(rows)}"
        )

    first = rows[0]
    # (chunk_id, doc_id, index, xxh64, title, contenu_id, contenu_type,
    #  document_number, bofip_url, publication_date, subjects,
    #  category_path, links_json, text, chunk_text)
    fields = {
        "doc_id": first[1],
        "title": first[4],
        "contenu_id": first[5],
        "contenu_type": first[6],
        "document_number": first[7],
        "url": first[8],
        "publication_date": first[9],
        "subjects": first[10],
        "category_path": first[11],
        "relations": json.loads(first[12]),
    }
    chunks = make_chunk_records(
        text_content=text_content,
        base_chunks=base_chunks,
        rows=rows,
        context_corpus="bofip",
    )
    return {
        "corpus": "bofip",
        "source_path": member["source_path"],
        "source_id": first[1],
        "fields": fields,
        "version": {
            "valid_from": None,
            "valid_to": None,
            "publication_date": parse_date_or_none(first[9]),
        },
        "units": unit_descriptor(text_content),
        "chunks": chunks,
        "warnings": [],
        "artifact": {
            "artifact_id": None,
            "sha256": sha256_hex(xml_bytes),
            "byte_length": len(xml_bytes),
            "retention": "workdir-moved-by-script",
            "member_digest": None,
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()

    manifest_path = args.manifest.resolve()
    manifest_dir = manifest_path.parent
    repo_root = manifest_dir.parent.parent

    import tomllib

    manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    members = []
    for entry in manifest["member"]:
        member = dict(entry)
        member["file"] = str((manifest_dir / entry["file"]).resolve())
        if entry.get("html"):
            member["html"] = str((manifest_dir / entry["html"]).resolve())
        members.append(member)

    stubbed = install_stubs()
    files_processing = import_files_processing(repo_root)
    files_processing._original_make_chunks = files_processing.make_chunks  # noqa: SLF001
    stubbed.append(
        "files_processing._embed_texts (deterministic zero placeholder vectors; embeddings out of parity scope)"
    )
    stubbed.append(
        "files_processing.get_recommended_chunk_size/get_recommended_chunk_overlap (manifest-pinned 7500/500)"
    )
    # Deterministic chunk constants, recorded in the capture metadata.
    files_processing.get_recommended_chunk_size = lambda model=None: manifest[
        "parity"
    ]["chunk_size"]
    files_processing.get_recommended_chunk_overlap = (
        lambda model, chunk_size: manifest["parity"]["chunk_overlap"]
    )

    documents = []
    for member in members:
        if member["corpus"] == "bofip":
            documents.append(capture_bofip(files_processing, member))
        else:
            documents.append(capture_legi_or_jade(files_processing, member))

    fixture_digests = {}
    for member in members:
        fixture_digests[member["source_path"]] = sha256_hex(Path(member["file"]).read_bytes())
        if member.get("html"):
            fixture_digests[f"{member['source_path']}#data.html"] = sha256_hex(
                Path(member["html"]).read_bytes()
            )

    parity = manifest["parity"]
    pipeline_version = read_pipeline_version(repo_root)
    capture = {
        "capture_version": CAPTURE_SCHEMA_VERSION,
        "pipeline": "python",
        "pipeline_version": (
            f"files_processing.py (PIPELINE_VERSION={pipeline_version}; "
            f"python={sys.version.split()[0]})"
        ),
        "embedding_model": None,
        "embedding_space": "stub:embeddings-out-of-parity-scope",
        "tokenizer": parity["length_function"],
        "tokenizer_revision": (
            f"python-{sys.version_info.major}.{sys.version_info.minor}-builtin-len"
        ),
        "chunker_version": CHUNKER_VERSION,
        "chunk_size": parity["chunk_size"],
        "chunk_overlap": parity["chunk_overlap"],
        "min_fill_ratio": parity.get("min_fill_ratio", 0.70),
        "length_function": parity["length_function"],
        "source_snapshot": parity.get("source_snapshot", "unversioned"),
        "selected_files_produced_by_smart_process_tax": False,
        "stubbed_dependencies": stubbed,
        "fixture_digests": fixture_digests,
        "privacy": {
            "scope": "public-golden-fixtures",
            "contains_private_query_content": False,
            "outbound_answer_requests": 0,
        },
        "documents": documents,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(capture, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"python capture: {len(documents)} document(s) -> {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
