#!/usr/bin/env python3
"""Unit tests for tools/check_theme_literals.py."""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_theme_literals as guard


class TestCheckThemeLiterals(unittest.TestCase):
    def test_mid_file_cfg_test_module_does_not_hide_following_production_code(self) -> None:
        source = '''
fn before() {
    let ok = "no color";
}

#[cfg(test)]
mod tests {
    const FIXTURE_HEX: &str = "#ff0000";
    const BRACE_STR: &str = "} not closing module";
    const RAW_BRACE: &str = r#"}"#;
    const CHAR_BRACE: char = '}';
    /* nested /* } */ comment */
    fn helper() {
        let _ = vec4(0.1, 0.2, 0.3, 1.0);
    }
}

fn after() {
    let leaked_hex = "#1f9d55";
    let leaked_vec = vec4(0.34, 0.42, 0.58, 1.0);
}
'''
        errors = guard.check_text(source, 'src/example.rs', is_rust=True)
        self.assertEqual(len(errors), 2, errors)
        self.assertIn('src/example.rs:19:', errors[0])
        self.assertIn('#1f9d55', errors[0])
        self.assertIn('src/example.rs:20:', errors[1])
        self.assertIn('vec4(0.34, 0.42, 0.58, 1.0)', errors[1])

    def test_cfg_test_enum_variant_does_not_hide_following_production_code(self) -> None:
        source = '''
enum Target {
    Journal,
    #[cfg(test)]
    ReplyPolicyChanged,
    #[cfg(test)]
    TupleVariant(String, u32),
    #[cfg(test)]
    StructVariant { color: &'static str },
    Production,
    #[cfg(test)]
    LastWithoutComma
}

const BAD: &str = "#abcdef";
'''
        errors = guard.check_text(source, 'src/hagency/ui.rs', is_rust=True)
        self.assertEqual(len(errors), 1, errors)
        self.assertIn('src/hagency/ui.rs:15:', errors[0])
        self.assertIn('#abcdef', errors[0])

    def test_cfg_test_single_line_and_where_clause_items(self) -> None:
        source = '''
#[cfg(test)]
use super::fixture::{A, B};

#[cfg(test)]
const TEST_COLOR: &str = "#112233";

#[cfg(test)]
#[allow(dead_code)]
fn generic_helper<T, U>()
where
    T: Copy,
    U: Clone,
{
    let _ = "#445566";
}

#[cfg(all(test, feature = "agent_chat"))]
mod feature_tests {
    const IGNORED: &str = "#778899";
}

#[cfg(any(test, feature = "prod_feature"))]
fn compiled_in_prod() {
    let _ = "#aa1122";
}
'''
        errors = guard.check_text(source, 'src/sample.rs', is_rust=True)
        self.assertEqual(len(errors), 1, errors)
        self.assertIn('src/sample.rs:25:', errors[0])
        self.assertIn('#aa1122', errors[0])

    def test_theme_content_exemption_and_non_empty_reason(self) -> None:
        source = '''
let allowed = "#ffffff"; // theme-content: fixed white glyph over dark photo scrim.
let forbidden = "#123456";
'''
        errors = guard.check_text(source, 'src/media.rs', is_rust=True)
        self.assertEqual(len(errors), 1, errors)
        self.assertIn('#123456', errors[0])

        missing_reason = 'let bad = "#ffffff"; // theme-content:   \n'
        with self.assertRaises(AssertionError):
            guard.check_text(missing_reason, 'src/media.rs', is_rust=True)

    def test_splash_files_and_neutral_translucent_overlays(self) -> None:
        splash = '''
// Comment with #ff3b30 should be ignored
/* Block comment with #123456 should be ignored */
mod.widgets.OverlayHover = View{
    draw_bg +: {
        color: #0000
        color_hover: if mod.widgets.RINX_DARK {#ffffff14} else {#0000000a}
        color_down: if mod.widgets.RINX_DARK {#ffffff24} else {#00000014}
    }
}
mod.widgets.LinkNote = Label{text: "https://example.com" draw_text.color: #xff3b30}
mod.widgets.OpaqueWhite = View{draw_bg.color: #ffffffff}
mod.widgets.TintedOverlay = View{draw_bg.color: #16233b80}
'''
        errors = guard.check_text(splash, 'apps/hagency/bundle/main.splash', is_rust=False)
        self.assertEqual(len(errors), 3, errors)
        self.assertIn('#xff3b30', errors[0])
        self.assertIn('#ffffffff', errors[1])
        self.assertIn('#16233b80', errors[2])

    def test_provider_and_standalone_test_files_are_skipped(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = {
                'src/theme.rs': 'const X: &str = "#112233";\n',
                'src/theme/packages.rs': 'const X: &str = "#112233";\n',
                'crates/owner-dashboard/src/theme.rs': 'const X: &str = "#112233";\n',
                'src/foo/tests.rs': 'const X: &str = "#112233";\n',
                'src/foo/bar_test.rs': 'const X: &str = "#112233";\n',
                'src/foo/bar_tests.rs': 'const X: &str = "#112233";\n',
                'src/foo/tests/fixture.rs': 'const X: &str = "#112233";\n',
                'crates/owner-dashboard/src/widget.rs': 'const X: &str = "#112233";\n',
                'apps/space-pulse/bundle/main.splash': 'View{draw_bg.color: #112233}\n',
            }
            for rel, content in files.items():
                path = root / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)

            errors = guard.scan_repo(root)
            self.assertEqual(len(errors), 2, errors)
            self.assertTrue(any('crates/owner-dashboard/src/widget.rs:1:' in e for e in errors))
            self.assertTrue(any('apps/space-pulse/bundle/main.splash:1:' in e for e in errors))


if __name__ == '__main__':
    unittest.main()
