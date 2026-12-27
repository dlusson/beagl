"""Pure canonical-payload root-draw rules for amendments 21 through 25.

This module contains no identity authority, bearer proof, construction token, or
manifest/executable credential. The UCI runner alone wires these pure rules to
verified executed-process evidence and to the exact canonical payload it hashes.
"""

from __future__ import annotations

import re
from typing import Any


ROOT_DRAW_REASON = "independent-insufficient-material-root-draw"
MAX_ENGINE_DEPTH = 0xFFFFFFFF
_MAX_HALFMOVE_CLOCK = 0xFF
_MAX_FULLMOVE_NUMBER = 0xFFFF
Square = tuple[int, int]
Board = dict[Square, str]


class RootDrawEvidenceError(ValueError):
    pass


def _parse_fen(fen: str) -> tuple[Board, str, int, str, str]:
    fields = fen.split()
    if len(fields) != 6 or fields[1] not in {"w", "b"}:
        raise RootDrawEvidenceError(f"invalid six-field FEN: {fen!r}")
    if fields[2] != "-" and re.fullmatch(r"K?Q?k?q?", fields[2]) is None:
        raise RootDrawEvidenceError(f"invalid FEN castling field: {fen!r}")
    if fields[3] != "-" and re.fullmatch(r"[a-h][36]", fields[3]) is None:
        raise RootDrawEvidenceError(f"invalid FEN en-passant field: {fen!r}")
    if (
        re.fullmatch(r"[0-9]+", fields[4]) is None
        or re.fullmatch(r"[0-9]+", fields[5]) is None
    ):
        raise RootDrawEvidenceError(f"invalid FEN move clocks: {fen!r}")
    try:
        halfmove_clock = int(fields[4])
        fullmove_number = int(fields[5])
    except ValueError as error:
        raise RootDrawEvidenceError(f"invalid FEN move clocks: {fen!r}") from error
    if not (
        0 <= halfmove_clock <= _MAX_HALFMOVE_CLOCK
        and 1 <= fullmove_number <= _MAX_FULLMOVE_NUMBER
    ):
        raise RootDrawEvidenceError(
            f"FEN move clocks exceed engine u8/u16 bounds: {fen!r}"
        )
    rows = fields[0].split("/")
    if len(rows) != 8:
        raise RootDrawEvidenceError(f"invalid FEN board: {fen!r}")
    board: Board = {}
    white_kings = black_kings = 0
    for row_index, row in enumerate(rows):
        x = 0
        y = 7 - row_index
        for symbol in row:
            if symbol in "12345678":
                x += int(symbol)
                continue
            if symbol not in "prnbqkPRNBQK" or x >= 8:
                raise RootDrawEvidenceError(f"invalid FEN piece placement: {fen!r}")
            board[(x, y)] = symbol
            x += 1
            if symbol == "K":
                white_kings += 1
            elif symbol == "k":
                black_kings += 1
        if x != 8:
            raise RootDrawEvidenceError(f"invalid FEN row width: {fen!r}")
    if white_kings != 1 or black_kings != 1:
        raise RootDrawEvidenceError(f"FEN must have exactly one king per side: {fen!r}")
    return board, fields[1], halfmove_clock, fields[2], fields[3]


def _color(symbol: str) -> str:
    return "w" if symbol.isupper() else "b"


def _path_clear(board: Board, source: Square, destination: Square) -> bool:
    dx = destination[0] - source[0]
    dy = destination[1] - source[1]
    step_x = (dx > 0) - (dx < 0)
    step_y = (dy > 0) - (dy < 0)
    current = source[0] + step_x, source[1] + step_y
    while current != destination:
        if current in board:
            return False
        current = current[0] + step_x, current[1] + step_y
    return True


def _attacks(board: Board, source: Square, destination: Square) -> bool:
    symbol = board[source].lower()
    dx = destination[0] - source[0]
    dy = destination[1] - source[1]
    if symbol == "k":
        return max(abs(dx), abs(dy)) == 1
    if symbol == "n":
        return (abs(dx), abs(dy)) in {(1, 2), (2, 1)}
    if symbol == "b":
        return abs(dx) == abs(dy) and dx != 0 and _path_clear(board, source, destination)
    return False


def _square_attacked(board: Board, square: Square, by_side: str) -> bool:
    return any(
        _color(symbol) == by_side and _attacks(board, source, square)
        for source, symbol in board.items()
    )


def _king_square(board: Board, side: str) -> Square:
    king = "K" if side == "w" else "k"
    return next(square for square, symbol in board.items() if symbol == king)


def _independent_sparse_board(fen: str) -> tuple[Board, str] | None:
    board, side, halfmove_clock, castling, en_passant = _parse_fen(fen)
    # Overlapping 50-move draws and inconsistent rights stay under the original
    # inconclusive rule rather than being hidden by the material exemption.
    if halfmove_clock >= 100 or castling != "-" or en_passant != "-":
        return None
    white_minor = sum(symbol in "NB" for symbol in board.values())
    black_minor = sum(symbol in "nb" for symbol in board.values())
    if any(symbol.lower() in "prq" for symbol in board.values()):
        return None
    if (white_minor, black_minor) not in {(0, 0), (1, 0), (0, 1)}:
        return None
    # The side that just moved may not have left its own king attacked.
    previous_side = "b" if side == "w" else "w"
    if _square_attacked(board, _king_square(board, previous_side), side):
        raise RootDrawEvidenceError(f"illegal FEN with previous-side king attacked: {fen!r}")
    return board, side


def _legal_sparse_move(board: Board, side: str, move: str) -> bool:
    if re.fullmatch(r"[a-h][1-8][a-h][1-8]", move) is None:
        return False
    source = ord(move[0]) - ord("a"), int(move[1]) - 1
    destination = ord(move[2]) - ord("a"), int(move[3]) - 1
    if source == destination or source not in board:
        return False
    symbol = board[source]
    if _color(symbol) != side:
        return False
    target = board.get(destination)
    if target is not None and (_color(target) == side or target.lower() == "k"):
        return False
    lower = symbol.lower()
    dx = destination[0] - source[0]
    dy = destination[1] - source[1]
    if lower == "k":
        geometry = max(abs(dx), abs(dy)) == 1
    elif lower == "n":
        geometry = (abs(dx), abs(dy)) in {(1, 2), (2, 1)}
    elif lower == "b":
        geometry = abs(dx) == abs(dy) and dx != 0 and _path_clear(board, source, destination)
    else:
        geometry = False
    if not geometry:
        return False
    child = dict(board)
    del child[source]
    child[destination] = symbol
    previous_side = "b" if side == "w" else "w"
    return not _square_attacked(child, _king_square(child, side), previous_side)


def _exact_engine_depth_command(command: Any) -> bool:
    if not isinstance(command, str):
        return False
    match = re.fullmatch(r"go depth ([0-9]+)", command)
    if match is None:
        return False
    try:
        depth = int(match.group(1))
    except ValueError:
        return False
    # crates/engine/src/search.rs defines Depth(u32). An overflowing parse is
    # discarded by uci.rs and can fall through to MoveTime(10ms), so it must
    # never be treated as a depth-limited completed search.
    return 1 <= depth <= MAX_ENGINE_DEPTH


def _root_draw_report_signature(final: dict[str, Any]) -> bool:
    """Primitive report check used by the runner's non-importable classify closure."""
    return (
        final["depth"] == 0
        and final["seldepth"] == 0
        and final["score_kind"] == "cp"
        and final["score_value"] == 0
        and final["nodes"] == 0
        # Owner-approved amendment 25 permits only 0/1 ms clock rounding.
        and 0 <= final["time_ms"] <= 1
        and final["nps"] == 0
    )
