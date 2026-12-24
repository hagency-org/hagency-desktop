//! This module provides dummy TSP-related widgets that do nothing.
//!
//! We only need to define dummy widgets for TSP-specific widgets that are used
//! from non-TSP DSL code, i.e., any widgets that exist on the boundary between
//! TSP and non-TSP code.
//!
//! App registration selects this module or the TSP implementation at compile
//! time. Both register the same public widget names under mod.widgets.

use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.TspSettingsScreen = View {
        width: Fill, height: 0
        flow: Down
    }

    mod.widgets.CreateWalletModal = View {
        visible: false,
    }

    mod.widgets.CreateDidModal = View {
        visible: false,
    }

    mod.widgets.TspVerifyUser = View {
        height: 50
        width: Fill,
    }

    mod.widgets.TspVerificationModal = View {
        visible: false
    }

    mod.widgets.TspSignAnycastCheckbox = View {
        visible: false
    }

    mod.widgets.TspSignIndicator = View {
        visible: false
    }
}
