use super::*;

/// The `+` tab: tick which agent tools get a tab on the home screen. Ticking
/// is saved to `config.json` (`visible_tools`) on Enter; unticked tools keep
/// working through the CLI and proxy, they just have no tab.
#[derive(Debug, Clone)]
pub struct ToolPickerState {
    /// Index into `ToolKind::ALL`.
    pub selected: usize,
    /// Tick states in `ToolKind::ALL` order.
    pub ticked: Vec<bool>,
}

impl App {
    pub fn is_picking_tools(&self) -> bool {
        self.tool_picker.is_some()
    }

    pub fn open_tool_picker(&mut self, core: &Core) {
        let visible = core.config().visible_tool_kinds();
        self.tool_picker = Some(ToolPickerState {
            selected: ToolKind::ALL
                .iter()
                .position(|t| *t == self.tool)
                .unwrap_or(0),
            ticked: ToolKind::ALL.iter().map(|t| visible.contains(t)).collect(),
        });
    }

    pub fn close_tool_picker(&mut self) {
        self.tool_picker = None;
    }

    pub fn tool_picker_step(&mut self, forward: bool) {
        if let Some(p) = self.tool_picker.as_mut() {
            let n = ToolKind::ALL.len();
            p.selected = if forward {
                (p.selected + 1) % n
            } else {
                (p.selected + n - 1) % n
            };
        }
    }

    pub fn tool_picker_toggle(&mut self) {
        if let Some(p) = self.tool_picker.as_mut() {
            if let Some(t) = p.ticked.get_mut(p.selected) {
                *t = !*t;
            }
        }
    }

    /// Persist the ticked tools and close. An empty selection is allowed: the
    /// current tool is always shown, so the tab bar never disappears.
    pub fn tool_picker_commit(&mut self, core: &Core) {
        let Some(p) = self.tool_picker.take() else {
            return;
        };
        let tools: Vec<ToolKind> = ToolKind::ALL
            .iter()
            .zip(&p.ticked)
            .filter(|(_, on)| **on)
            .map(|(t, _)| *t)
            .collect();
        let saved = core.update_visible_tools(&tools).map(|()| tools.len());
        self.reload(core);
        self.message = Some(match saved {
            Ok(n) => format!("{n} tools shown"),
            Err(e) => format!("Error: {e}"),
        });
    }
}
