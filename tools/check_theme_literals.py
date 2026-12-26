#!/usr/bin/env python3
"""Keep fixed interface palettes out of Rinx pages (ADR 0009).

Transparent shader values do not select a palette. Other fixed colors need a
local `theme-content:` explanation. Theme providers and test data own defaults;
they are not interface consumers. Also catch numeric Rust vec4 color mirrors.
"""
from __future__ import annotations

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
HEX = re.compile(r"(?<!\w)#x?([\da-fA-F]{3,8})\b")
VECTOR = re.compile(
    r"vec4\(\s*(-?[\d.]+)\s*,\s*(-?[\d.]+)\s*,\s*(-?[\d.]+)\s*,\s*(-?[\d.]+)\s*\)"
)

SCAN_ROOTS = (
    ('src', '*.rs'),
    ('apps/article-editor/native', '*.rs'),
    ('crates/owner-dashboard/src', '*.rs'),
    ('crates/article-makepad/src', '*.rs'),
    ('apps/hagency/bundle', '*.splash'),
    ('apps/space-pulse/bundle', '*.splash'),
)

PROVIDER_FILES = {
    Path('src/theme.rs'),
    Path('crates/owner-dashboard/src/theme.rs'),
}
PROVIDER_DIRS = {
    Path('src/theme'),
}

_SEMI_ONLY_KEYWORDS = {'use', 'let', 'static', 'type'}
_BLOCK_OR_SEMI_KEYWORDS = {
    'mod', 'fn', 'impl', 'struct', 'enum', 'trait', 'union', 'macro_rules',
}


def is_provider(rel_path: Path) -> bool:
    if rel_path in PROVIDER_FILES:
        return True
    return any(parent in PROVIDER_DIRS for parent in rel_path.parents)


def is_test_file(rel_path: Path) -> bool:
    if 'tests' in rel_path.parts:
        return True
    name = rel_path.name
    return name == 'tests.rs' or name.endswith('_test.rs') or name.endswith('_tests.rs')


def _blank_span(chars: list[str], start: int, end: int) -> None:
    for idx in range(start, end):
        if chars[idx] != '\n':
            chars[idx] = ' '


def _is_ident_start(ch: str) -> bool:
    return ch.isalpha() or ch == '_'


def _is_ident_cont(ch: str) -> bool:
    return ch.isalnum() or ch == '_'


def _scan_raw_string(source: str, pos: int) -> int | None:
    """If `pos` starts a Rust raw string (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`),
    return the end index (exclusive); otherwise return None.
    """
    n = len(source)
    i = pos
    if i < n and source[i] in ('b', 'c'):
        i += 1
    if i >= n or source[i] != 'r':
        return None
    i += 1
    hashes = 0
    while i < n and source[i] == '#':
        hashes += 1
        i += 1
    if i >= n or source[i] != '"':
        return None
    i += 1
    closing = '"' + ('#' * hashes)
    end = source.find(closing, i)
    return n if end == -1 else end + len(closing)


def _scan_quoted_string(source: str, pos: int) -> int:
    """Scan a `"..."` string starting at the opening quote `pos`."""
    n = len(source)
    i = pos + 1
    while i < n:
        ch = source[i]
        if ch == '\\':
            i += 2
            continue
        if ch == '"':
            return i + 1
        i += 1
    return n


def _scan_char_literal(source: str, pos: int) -> int | None:
    """If `pos` starts a Rust char/byte literal (`'a'`, `'\\''`, `'\\u{...}'`),
    return the end index (exclusive); otherwise return None (e.g. lifetime `'a`).
    """
    n = len(source)
    if pos >= n or source[pos] != "'":
        return None
    if pos + 1 >= n:
        return None
    if source[pos + 1] == '\\':
        i = pos + 2
        while i < n and source[i] != '\n':
            if source[i] == "'":
                return i + 1
            if source[i] == '\\':
                i += 2
                continue
            i += 1
        return None
    if pos + 2 < n and source[pos + 1] != '\n' and source[pos + 2] == "'":
        return pos + 3
    return None


def _tokenize_rust(source: str) -> tuple[list[tuple[str, str, int, int]], list[tuple[int, int]]]:
    """Lex Rust source into `(kind, text, start, end)` tokens and comment spans."""
    n = len(source)
    i = 0
    tokens: list[tuple[str, str, int, int]] = []
    comments: list[tuple[int, int]] = []

    while i < n:
        ch = source[i]

        # Whitespace
        if ch.isspace():
            i += 1
            continue

        # Line comment
        if ch == '/' and i + 1 < n and source[i + 1] == '/':
            start = i
            end = source.find('\n', i + 2)
            i = n if end == -1 else end
            comments.append((start, i))
            continue

        # Nested block comment
        if ch == '/' and i + 1 < n and source[i + 1] == '*':
            start = i
            i += 2
            depth = 1
            while i < n and depth > 0:
                if source[i] == '/' and i + 1 < n and source[i + 1] == '*':
                    depth += 1
                    i += 2
                elif source[i] == '*' and i + 1 < n and source[i + 1] == '/':
                    depth -= 1
                    i += 2
                else:
                    i += 1
            comments.append((start, i))
            continue

        # Raw strings: r"...", r#"..."#, br#"..."#, cr#"..."#
        raw_end = _scan_raw_string(source, i)
        if raw_end is not None:
            tokens.append(('STRING', source[i:raw_end], i, raw_end))
            i = raw_end
            continue

        # Byte / C strings: b"...", c"..."
        if ch in ('b', 'c') and i + 1 < n and source[i + 1] == '"':
            end = _scan_quoted_string(source, i + 1)
            tokens.append(('STRING', source[i:end], i, end))
            i = end
            continue

        # Byte char literal: b'x'
        if ch == 'b' and i + 1 < n and source[i + 1] == "'":
            char_end = _scan_char_literal(source, i + 1)
            if char_end is not None:
                tokens.append(('STRING', source[i:char_end], i, char_end))
                i = char_end
                continue

        # Normal string
        if ch == '"':
            end = _scan_quoted_string(source, i)
            tokens.append(('STRING', source[i:end], i, end))
            i = end
            continue

        # Char literal vs lifetime
        if ch == "'":
            char_end = _scan_char_literal(source, i)
            if char_end is not None:
                tokens.append(('STRING', source[i:char_end], i, char_end))
                i = char_end
                continue
            start = i
            i += 1
            while i < n and _is_ident_cont(source[i]):
                i += 1
            tokens.append(('OTHER', source[start:i], start, i))
            continue

        # Identifier / keyword
        if _is_ident_start(ch):
            start = i
            i += 1
            while i < n and _is_ident_cont(source[i]):
                i += 1
            tokens.append(('IDENT', source[start:i], start, i))
            continue

        # Number
        if ch.isdigit():
            start = i
            i += 1
            while i < n and (source[i].isalnum() or source[i] == '_'):
                i += 1
            tokens.append(('OTHER', source[start:i], start, i))
            continue

        # Punctuation
        tokens.append(('PUNCT', ch, i, i + 1))
        i += 1

    return tokens, comments


def _find_matching_bracket(tokens: list[tuple[str, str, int, int]], open_idx: int) -> int | None:
    open_ch = tokens[open_idx][1]
    close_ch = {'[': ']', '(': ')', '{': '}'}[open_ch]
    depth = 0
    for idx in range(open_idx, len(tokens)):
        tok = tokens[idx]
        if tok[0] == 'PUNCT':
            if tok[1] == open_ch:
                depth += 1
            elif tok[1] == close_ch:
                depth -= 1
                if depth == 0:
                    return idx
    return None


def _is_cfg_test_inner(inner: list[tuple[str, str, int, int]]) -> bool:
    """Return True for `cfg(test)` and `cfg(all(..., test, ...))`."""
    if len(inner) < 4:
        return False
    if inner[0][1] != 'cfg' or inner[1][1] != '(' or inner[-1][1] != ')':
        return False
    args = inner[2:-1]
    if len(args) == 1 and args[0][0] == 'IDENT' and args[0][1] == 'test':
        return True
    if (
        len(args) >= 4
        and args[0][0] == 'IDENT'
        and args[0][1] == 'all'
        and args[1][1] == '('
        and args[-1][1] == ')'
    ):
        # Check top-level comma-separated predicates inside `all(...)`.
        depth = 0
        part: list[tuple[str, str, int, int]] = []
        for tok in args[2:-1]:
            if tok[0] == 'PUNCT' and tok[1] in '([{':
                depth += 1
                part.append(tok)
            elif tok[0] == 'PUNCT' and tok[1] in ')]}':
                depth -= 1
                part.append(tok)
            elif tok[0] == 'PUNCT' and tok[1] == ',' and depth == 0:
                if len(part) == 1 and part[0][0] == 'IDENT' and part[0][1] == 'test':
                    return True
                part = []
            else:
                part.append(tok)
        if len(part) == 1 and part[0][0] == 'IDENT' and part[0][1] == 'test':
            return True
    return False


def _classify_item(tokens: list[tuple[str, str, int, int]], idx: int) -> str:
    """Classify the Rust item starting at `idx` after outer attributes.

    Returns:
      - 'SEMI_ONLY': `use`, `let`, `static`, `type`, or non-fn `const`
      - 'BLOCK_OR_SEMI': `mod`, `fn`, `impl`, `struct`, `enum`, `trait`, `union`,
                         `extern`, `macro_rules`
      - 'ITEM_OR_ARM': enum variant, struct field, match arm, or expression
    """
    n = len(tokens)
    j = idx
    while j < n:
        kind, text, _, _ = tokens[j]
        if kind != 'IDENT':
            return 'ITEM_OR_ARM'
        if text == 'pub':
            j += 1
            if j < n and tokens[j][0] == 'PUNCT' and tokens[j][1] == '(':
                close = _find_matching_bracket(tokens, j)
                if close is None:
                    return 'ITEM_OR_ARM'
                j = close + 1
            continue
        if text in ('default', 'async', 'unsafe'):
            j += 1
            continue
        if text == 'const':
            if j + 1 < n and tokens[j + 1][0] == 'IDENT' and tokens[j + 1][1] in ('fn', 'unsafe'):
                j += 1
                continue
            return 'SEMI_ONLY'
        if text == 'extern':
            return 'BLOCK_OR_SEMI'
        if text in _SEMI_ONLY_KEYWORDS:
            return 'SEMI_ONLY'
        if text in _BLOCK_OR_SEMI_KEYWORDS:
            return 'BLOCK_OR_SEMI'
        return 'ITEM_OR_ARM'
    return 'ITEM_OR_ARM'


def _skip_annotated_item(tokens: list[tuple[str, str, int, int]], idx: int) -> int:
    """Given `idx` immediately after a `#[cfg(test)]` attribute, return the token
    index immediately after the annotated item.
    """
    n = len(tokens)
    # Skip any stacked outer attributes `#[...]`.
    while (
        idx + 1 < n
        and tokens[idx][0] == 'PUNCT'
        and tokens[idx][1] == '#'
        and tokens[idx + 1][0] == 'PUNCT'
        and tokens[idx + 1][1] == '['
    ):
        close = _find_matching_bracket(tokens, idx + 1)
        if close is None:
            return n
        idx = close + 1

    if idx >= n:
        return n

    mode = _classify_item(tokens, idx)
    paren = 0
    bracket = 0
    brace = 0

    while idx < n:
        kind, text, _, _ = tokens[idx]
        if kind == 'PUNCT':
            if paren == 0 and bracket == 0 and brace == 0:
                if text == ';':
                    return idx + 1
                if text == ',' and mode == 'ITEM_OR_ARM':
                    return idx + 1
                if text in ('}', ')', ']'):
                    # Enclosing block/tuple closed (e.g. last enum variant without trailing comma).
                    return idx

            if text == '(':
                paren += 1
            elif text == ')':
                paren = max(0, paren - 1)
            elif text == '[':
                bracket += 1
            elif text == ']':
                bracket = max(0, bracket - 1)
            elif text == '{':
                brace += 1
            elif text == '}':
                brace -= 1
                if brace == 0 and paren == 0 and bracket == 0:
                    if mode == 'SEMI_ONLY':
                        idx += 1
                        continue
                    next_idx = idx + 1
                    if (
                        next_idx < n
                        and tokens[next_idx][0] == 'IDENT'
                        and tokens[next_idx][1] == 'else'
                    ):
                        idx = next_idx
                        continue
                    if (
                        next_idx < n
                        and tokens[next_idx][0] == 'PUNCT'
                        and tokens[next_idx][1] in (',', ';')
                    ):
                        return next_idx + 1
                    return next_idx
        idx += 1

    return n


def strip_rust_test_items_and_comments(source: str) -> str:
    """Return Rust source with comments and `#[cfg(test)]`-scoped items blanked out,
    preserving newlines so line numbers remain unchanged.
    """
    tokens, comments = _tokenize_rust(source)
    chars = list(source)

    for start, end in comments:
        _blank_span(chars, start, end)

    n = len(tokens)
    i = 0
    brace_depth = 0
    while i < n:
        kind, text, start, _ = tokens[i]

        # Inner attribute `#![cfg(test)]`: skips the remainder of the current scope/file.
        if (
            kind == 'PUNCT'
            and text == '#'
            and i + 2 < n
            and tokens[i + 1][0] == 'PUNCT'
            and tokens[i + 1][1] == '!'
            and tokens[i + 2][0] == 'PUNCT'
            and tokens[i + 2][1] == '['
        ):
            close = _find_matching_bracket(tokens, i + 2)
            if close is not None:
                if _is_cfg_test_inner(tokens[i + 3:close]):
                    if brace_depth == 0:
                        _blank_span(chars, start, len(source))
                        break
                    # Skip until the closing `}` of the current block.
                    depth = 1
                    j = close + 1
                    while j < n and depth > 0:
                        if tokens[j][0] == 'PUNCT':
                            if tokens[j][1] == '{':
                                depth += 1
                            elif tokens[j][1] == '}':
                                depth -= 1
                                if depth == 0:
                                    break
                        j += 1
                    end_offset = tokens[j][2] if j < n else len(source)
                    _blank_span(chars, start, end_offset)
                    i = j
                    continue
                i = close + 1
                continue

        # Outer attribute `#[cfg(test)]`
        if (
            kind == 'PUNCT'
            and text == '#'
            and i + 1 < n
            and tokens[i + 1][0] == 'PUNCT'
            and tokens[i + 1][1] == '['
        ):
            close = _find_matching_bracket(tokens, i + 1)
            if close is not None:
                if _is_cfg_test_inner(tokens[i + 2:close]):
                    after = _skip_annotated_item(tokens, close + 1)
                    end_offset = tokens[after - 1][3] if after > i else tokens[close][3]
                    _blank_span(chars, start, end_offset)
                    i = after
                    continue
                i = close + 1
                continue

        if kind == 'PUNCT':
            if text == '{':
                brace_depth += 1
            elif text == '}':
                brace_depth = max(0, brace_depth - 1)
        i += 1

    return ''.join(chars)


def strip_splash_comments(source: str) -> str:
    """Return Splash source with `//` and `/* ... */` comments blanked out,
    respecting string literals and preserving newlines.
    """
    n = len(source)
    chars = list(source)
    i = 0
    while i < n:
        ch = source[i]
        if ch == '"':
            i = _scan_quoted_string(source, i)
            continue
        if ch == '/' and i + 1 < n and source[i + 1] == '/':
            start = i
            end = source.find('\n', i + 2)
            i = n if end == -1 else end
            _blank_span(chars, start, i)
            continue
        if ch == '/' and i + 1 < n and source[i + 1] == '*':
            start = i
            i += 2
            while i < n:
                if source[i] == '*' and i + 1 < n and source[i + 1] == '/':
                    i += 2
                    break
                i += 1
            _blank_span(chars, start, i)
            continue
        i += 1
    return ''.join(chars)


def check_text(source: str, label: str, *, is_rust: bool = True) -> list[str]:
    stripped = (
        strip_rust_test_items_and_comments(source)
        if is_rust
        else strip_splash_comments(source)
    )
    raw_lines = source.splitlines()
    code_lines = stripped.splitlines()
    errors: list[str] = []
    for line_no, (raw_line, code) in enumerate(zip(raw_lines, code_lines), 1):
        if not code.strip():
            continue
        if 'theme-content:' in raw_line:
            assert raw_line.split('theme-content:')[1].strip(), (label, line_no)
            continue
        for match in HEX.finditer(code):
            digits = match[1]
            # Transparent fills and neutral translucent black/white masks, scrims, and overlays.
            if len(digits) in (4, 8):
                alpha = digits[-(len(digits) // 4):]
                rgb = digits[:-len(alpha)]
                if int(alpha, 16) == 0 or (
                    set(rgb.lower()) in ({'0'}, {'f'})
                    and int(alpha, 16) < (16 ** len(alpha) - 1)
                ):
                    continue
            errors.append(f'{label}:{line_no}: explain {match[0]} or use a semantic role')
        for match in VECTOR.finditer(code):
            values = list(map(float, match.groups()))
            if values[3] == 0 or values == [-1] * 4:  # transparent or framework sentinel
                continue
            errors.append(f'{label}:{line_no}: use an instance theme value for {match[0]}')
    return errors


def check(path: Path, root: Path = ROOT) -> list[str]:
    rel = path.relative_to(root)
    if is_provider(rel) or is_test_file(rel):
        return []
    return check_text(
        path.read_text(),
        rel.as_posix(),
        is_rust=(path.suffix == '.rs'),
    )


def scan_repo(root: Path = ROOT) -> list[str]:
    errors: list[str] = []
    for rel_dir, pattern in SCAN_ROOTS:
        base = root / rel_dir
        if not base.exists():
            continue
        for path in sorted(base.rglob(pattern)):
            errors.extend(check(path, root))
    return errors


def main() -> int:
    errors = scan_repo(ROOT)
    if errors:
        print('\n'.join(errors), file=sys.stderr)
        return 1
    print('Theme literal guard passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())
