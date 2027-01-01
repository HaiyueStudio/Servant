//! The policy and the redacted regression harness never receive an input backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halt {
    Scope,
    Locked,
    Foreground,
    Moved,
    Dpi,
    Covered,
    Changed,
    Stale,
    Takeover,
    Cancelled,
    Capture,
    Verify,
    Space,
}
pub type Check<T> = Result<T, Halt>;

impl Halt {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Scope => "目标已关闭或不在授权范围",
            Self::Locked => "桌面已锁定、休眠或不可用",
            Self::Foreground => "测试窗已失去焦点",
            Self::Moved => "目标位置或尺寸改变",
            Self::Dpi => "屏幕缩放改变",
            Self::Covered => "目标被遮挡、最小化或移出屏幕",
            Self::Changed => "输入或目标内容已改变",
            Self::Stale => "观察已过期",
            Self::Takeover => "检测到键鼠操作，已交还控制",
            Self::Cancelled => "已取消，待执行动作已清空",
            Self::Capture => "无法单独观察目标控件",
            Self::Verify => "写入结果未能核实，请检查表单",
            Self::Space => "目标旁没有足够空间，请将窗口移至屏幕一侧",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area(pub i32, pub i32, pub i32, pub i32);
impl Area {
    pub fn intersects(self, b: Self) -> bool {
        self.0 < b.2 && b.0 < self.2 && self.1 < b.3 && b.1 < self.3
    }
    pub fn contains(self, b: Self) -> bool {
        self.0 <= b.0 && self.1 <= b.1 && self.2 >= b.2 && self.3 >= b.3
    }
    // Use physical pixels, including monitors to the left of the primary.
    pub fn beside(self, work: Self, n: i32) -> Check<(i32, i32)> {
        if n <= 0 || work.2 - work.0 < n || work.3 - work.1 < n {
            return Err(Halt::Space);
        }
        let gap = (n / 24).max(4);
        let x = ((self.0 + self.2 - n) / 2).clamp(work.0, work.2 - n);
        let y = ((self.1 + self.3 - n) / 2).clamp(work.1, work.3 - n);
        [
            (self.2 + gap, y),
            (self.0 - n - gap, y),
            (x, self.3 + gap),
            (x, self.1 - gap - n),
        ]
        .into_iter()
        .find(|&(a, b)| work.contains(Area(a, b, a + n, b + n)))
        .ok_or(Halt::Space)
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub owner: u32,
    pub root: usize,
    pub edit: usize,
    pub field: Area,
    pub form: Area,
    pub dpi: u32,
    pub pixels: u32,
    pub when: u64,
}
pub const MAX_AGE: u64 = 30_000;
impl Snapshot {
    pub fn check(self, now: Check<Self>) -> Check<()> {
        let other = now?;
        if (self.owner, self.root, self.edit) != (other.owner, other.root, other.edit) {
            return Err(Halt::Scope);
        }
        if self.dpi != other.dpi {
            return Err(Halt::Dpi);
        }
        if self.form != other.form || self.field != other.field {
            return Err(Halt::Moved);
        }
        if self.pixels != other.pixels {
            return Err(Halt::Changed);
        }
        if other.when.wrapping_sub(self.when) > MAX_AGE {
            return Err(Halt::Stale);
        }
        Ok(())
    }
}

// Only an enum crosses this boundary. Synthetic handles, pixels and times are
// recreated here. Neither approval, actual content nor a replayable job exists.
#[derive(Debug, PartialEq)]
pub struct Regression {
    pub expected: Halt,
    pub legacy: Check<()>,
    pub guarded: Check<()>,
}
pub fn reproduce(reason: Halt) -> Option<Regression> {
    let base = Snapshot {
        owner: 1,
        root: 2,
        edit: 3,
        field: Area(80, 90, 210, 120),
        form: Area(20, 20, 400, 400),
        dpi: 96,
        pixels: 4,
        when: 2000,
    };
    let mut next = base;
    match reason {
        Halt::Moved => {
            next.form.0 += 32;
            next.field.0 += 32;
        }
        Halt::Dpi => next.dpi = 144,
        Halt::Scope => next.edit += 1,
        Halt::Stale => next.when += MAX_AGE + 1,
        Halt::Changed => next.pixels += 1,
        // A cancellation is terminal. Never turn it into a fixture or an action.
        _ => return None,
    }
    // Baseline deliberately models the former assumption that the same top-level
    // handle is sufficient. It cannot call the native writer.
    let legacy = if base.root == next.root {
        Ok(())
    } else {
        Err(Halt::Scope)
    };
    Some(Regression {
        expected: reason,
        legacy,
        guarded: base.check(Ok(next)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_coordinates_fail_the_legacy_model_only() {
        for fault in [
            Halt::Moved,
            Halt::Dpi,
            Halt::Scope,
            Halt::Stale,
            Halt::Changed,
        ] {
            let record = reproduce(fault).unwrap();
            assert_eq!(record.legacy, Ok(()));
            assert_eq!(record.guarded, Err(record.expected));
        }
        assert_eq!(reproduce(Halt::Cancelled), None);
    }
    #[test]
    fn placement_uses_signed_monitor_pixels() {
        for dpi in [96, 120, 144, 192] {
            let n = 256 * dpi / 96;
            let work = Area(-2400, -320, 0, 870);
            for form in [Area(-2360, -300, -1650, 500), Area(-840, 0, -40, 800)] {
                let (x, y) = form.beside(work, n).unwrap();
                let body = Area(x, y, x + n, y + n);
                assert!(work.contains(body) && !body.intersects(form));
            }
        }
        let tiny = Area(0, 0, 300, 300);
        assert_eq!(tiny.beside(tiny, 256), Err(Halt::Space));
    }
}
