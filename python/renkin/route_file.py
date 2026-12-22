"""Read a route export off disk and audit it, from Python.

``renkin.audit_route(content, ...)`` (compiled) and
``renkin.audit_route_report(content, ...)`` (typed, pure Python) both take
route JSON as a *string*, deliberately: the audit pipeline hashes and
audits the text it was actually handed, so it never has to care where
that text came from. That leaves one real gap for the most common
real-world entry point, a planner's own output file on disk:
``aizynthcli``'s batch output is gzip-compressed by convention
(``--output out.json.gz``), and so is SynPlanner's ``--export_routes``
(``results.json.gz``). The ``renkin audit-route`` CLI decompresses such a
file transparently (``read_maybe_gzip`` in ``src/cli/audit_route.rs``); a Python
caller previously had to reimplement that themselves.

``audit_route_file(path, ...)`` closes exactly that gap and nothing else.
It is a thin pure-Python layer -- read the bytes, gunzip them if they
*are* gzip, decode UTF-8, then call the existing unchanged string API.
No Rust code is involved and no audit behavior changes: auditing
``out.json.gz`` and auditing a ``gunzip``-ed copy of it produce
byte-identical reports, including ``audit_manifest.input_sha256``, which
hashes the decompressed text rather than the on-disk encoding (see
``input_content_sha256`` in ``src/bridge/audit_route.rs``).

Deliberately mirrored from the CLI rather than reinvented:

* **Content sniffing, not the file extension.** The gzip magic bytes
  (``1f 8b``) decide, regardless of what the file is called -- nothing
  enforces that a ``.json.gz`` name matches the bytes inside, in either
  direction.
* **Regular files only, no symlinks.** These are externally produced
  artifacts read by a caller-supplied path, so the same boundary
  ``renkin::io_limits`` applies on the Rust side applies here.
* **A byte ceiling on both the compressed read and the decompressed
  result** (:data:`MAX_AUDIT_INPUT_BYTES`, 64 MiB, the CLI's own limit),
  so a small highly-compressible file cannot expand without bound.

Everything past that -- format detection, policy handling, every verdict
-- stays in the single shared pipeline, unchanged.
"""

import gzip
import io
import os
import stat
from typing import TYPE_CHECKING, Optional, Union

if TYPE_CHECKING:  # pragma: no cover - typing only
    from .audit_report import AuditRouteReport

__all__ = [
    "MAX_AUDIT_INPUT_BYTES",
    "read_route_text",
    "audit_route_file",
]

#: Byte ceiling applied to both the on-disk read and the decompressed
#: result, matching ``MAX_AUDIT_INPUT_BYTES`` in ``src/cli/audit_route.rs`` so the
#: CLI and this helper accept and reject the same files.
MAX_AUDIT_INPUT_BYTES = 64 * 1024 * 1024

_GZIP_MAGIC = b"\x1f\x8b"

PathLike = Union[str, "os.PathLike[str]"]


def _read_bounded_bytes(path: PathLike, what: str) -> bytes:
    """Read ``path`` as a regular, non-symlink file of bounded size.

    Opens the file first and inspects the *descriptor*, not the path, so
    the type/size checks apply to the bytes actually read rather than to
    whatever the path pointed at a moment earlier.
    """
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise ValueError("{}: {!s} is not a regular file".format(what, path))
        if st.st_size > MAX_AUDIT_INPUT_BYTES:
            raise ValueError(
                "resource_exhausted: {} {!s} exceeds {} bytes".format(
                    what, path, MAX_AUDIT_INPUT_BYTES
                )
            )
        with os.fdopen(fd, "rb") as handle:
            fd = -1  # ownership moved to the file object
            data = handle.read(MAX_AUDIT_INPUT_BYTES + 1)
    finally:
        if fd != -1:
            os.close(fd)
    if len(data) > MAX_AUDIT_INPUT_BYTES:
        raise ValueError(
            "resource_exhausted: {} {!s} exceeds {} bytes".format(
                what, path, MAX_AUDIT_INPUT_BYTES
            )
        )
    return data


def read_route_text(path: PathLike) -> str:
    """Return the route-export text at ``path``, gunzipping if needed.

    Gzip is detected from the leading magic bytes, not the filename, so a
    real ``aizynthcli --output out.json.gz`` batch file, a ``gunzip``-ed
    copy of it under any name, and a plain ``trees.json`` all work.

    Raises:
        ValueError: ``path`` is not a regular file, is larger than
            :data:`MAX_AUDIT_INPUT_BYTES` (before or after
            decompression), is corrupt gzip, or is not valid UTF-8.
        OSError: ``path`` cannot be opened (missing, unreadable, or a
            symlink, which is refused).
    """
    raw = _read_bounded_bytes(path, "audit input")
    if not raw.startswith(_GZIP_MAGIC):
        try:
            return raw.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise ValueError("{!s}: not valid UTF-8".format(path)) from exc

    try:
        with gzip.GzipFile(fileobj=io.BytesIO(raw)) as decoder:
            decompressed = decoder.read(MAX_AUDIT_INPUT_BYTES + 1)
    except (OSError, EOFError) as exc:
        # gzip raises OSError ("Not a gzipped file", "CRC check failed")
        # and EOFError (truncated member) for malformed input alike.
        raise ValueError("{!s}: failed to gzip-decompress".format(path)) from exc
    if len(decompressed) > MAX_AUDIT_INPUT_BYTES:
        raise ValueError(
            "resource_exhausted: decompressed audit input exceeds {} bytes".format(
                MAX_AUDIT_INPUT_BYTES
            )
        )
    try:
        return decompressed.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError("{!s}: not valid UTF-8".format(path)) from exc


def audit_route_file(
    path: PathLike,
    format: str = "auto",
    stock_path: Optional[PathLike] = None,
    policy: str = "standard",
) -> "AuditRouteReport":
    """Audit the route export at ``path``, returning the typed report.

    Equivalent to reading the file yourself (gunzipping it if it is
    gzipped) and calling :func:`renkin.audit_route_report` on the text --
    same formats, same policies, same verdicts, same errors. This is the
    Python counterpart of ``renkin audit-route <PATH>``.

    Args:
        path: A planner's route export: RENKIN-native JSON, or an
            AiZynthFinder / Syntheseus / SynPlanner export, plain or
            gzip-compressed.
        format: ``auto`` (default), ``renkin``, ``interchange``,
            ``aizynthfinder``, ``syntheseus`` or ``synplanner`` -- the
            same set the CLI's ``--format`` accepts.
        stock_path: Optional building-block file (one SMILES per line,
            as ``--stock`` takes). Omitted, stock checks report
            ``not_evaluable`` (``stock_not_provided``) rather than
            passing unchecked.
        policy: ``informational``, ``standard`` (default) or ``strict``.

    Returns:
        The same :class:`~renkin.audit_report.AuditRouteReport`
        :func:`renkin.audit_route_report` returns.

    Example:
        >>> import renkin
        >>> report = renkin.audit_route_file(
        ...     "output.json.gz",  # aizynthcli batch output, as written
        ...     format="aizynthfinder",
        ...     stock_path="data/building_blocks.smi",
        ... )
        >>> report.summary.passed, report.summary.fail
        (1, 2)
    """
    from .audit_report import audit_route_report

    content = read_route_text(path)
    stock_text = ""
    if stock_path is not None:
        stock_bytes = _read_bounded_bytes(stock_path, "stock input")
        try:
            stock_text = stock_bytes.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise ValueError("{!s}: not valid UTF-8".format(stock_path)) from exc

    return audit_route_report(
        content, format=format, stock_text=stock_text, policy=policy
    )
