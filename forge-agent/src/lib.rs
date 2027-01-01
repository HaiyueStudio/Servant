//! A tiny programming-by-example agent and WAT compiler. No WASI, host
//! imports, working directory, dependency resolution or untrusted build hooks.
use serde_json::json;

#[derive(Clone, Copy)]
enum Field {
    Day,
    Month,
    Width,
    Height,
}
impl Field {
    fn width(self) -> u32 {
        match self {
            Self::Day | Self::Month => 32,
            _ => 16,
        }
    }
    fn value(self, [d, w, h]: [u32; 3]) -> u32 {
        match self {
            Self::Day | Self::Month if d == 0 => 0x7fff_ffff,
            Self::Day => d,
            Self::Month => d / 100,
            Self::Width => w,
            Self::Height => h,
        }
    }
    fn emit(self) -> &'static str {
        match self {
            Self::Day => "(select (local.get $day) (i32.const 2147483647) (local.get $day))",
            Self::Month => {
                "(select (i32.div_u (local.get $day) (i32.const 100)) (i32.const 2147483647) (local.get $day))"
            }
            Self::Width => "(local.get $w)",
            Self::Height => "(local.get $h)",
        }
    }
}

fn emit(bytes: Vec<u8>) -> u64 {
    // The host discards the entire instance after retrieving this buffer.
    let packed = (bytes.as_ptr() as u64) << 32 | bytes.len() as u64;
    std::mem::forget(bytes);
    packed
}

#[unsafe(no_mangle)]
pub extern "C" fn synthesize(goal: u32) -> u64 {
    if goal > 3 {
        return 0;
    }
    let month = goal & 1 != 0;
    let size_first = goal & 2 != 0;
    let examples = [
        [20251219, 1440, 900],
        [20251220, 1440, 900],
        [20240511, 800, 1280],
        [0, 1920, 1080],
    ];
    let tests = examples.map(|row| {
        let [d, w, h] = row;
        let date = if d == 0 {
            0x7fff_ffff
        } else if month {
            d / 100
        } else {
            d
        };
        let size = (w as u64) * 65536 + h as u64;
        let wanted = if size_first {
            (size << 32) + date as u64
        } else {
            ((date as u64) << 32) + size
        };
        (row, wanted)
    });
    // Enumerate three-field pack programs. Select a program satisfying all
    // generated examples, then lower the selected instructions into WAT.
    use Field::*;
    let fields = [Day, Month, Width, Height];
    for a in fields {
        for b in fields {
            for c in fields {
                let program = [a, b, c];
                if program.iter().map(|f| f.width()).sum::<u32>() != 64 {
                    continue;
                }
                let test = |row| {
                    program
                        .iter()
                        .fold(0u64, |v, f| (v << f.width()) | f.value(row) as u64)
                };
                if !tests.iter().all(|&(row, expected)| test(row) == expected) {
                    continue;
                }
                let mut source = String::from(
                    "(module (func (export \"group\") (param $day i32) (param $w i32) (param $h i32) (result i64)\n  i64.const 0\n",
                );
                for f in program {
                    source.push_str(&format!(
                        "  i64.const {} i64.shl\n  {} i64.extend_i32_u i64.or\n",
                        f.width(),
                        f.emit()
                    ));
                }
                source.push_str("))");
                let date = if month { "月份" } else { "日期" };
                let order = if size_first {
                    format!("分辨率 → {date}")
                } else {
                    format!("{date} → 分辨率")
                };
                return emit(json!({
            "manifest":{"abi":1,"id":"screenshot.archive","permission":"image.dimensions-date","goal":goal},
            "source":source,"tests":tests,
            "notes":format!("按{order}分组，缺少日期时标注未知，损坏项单列。只返回数字分组键，原图不变。")
        }).to_string().into_bytes());
            }
        }
    }
    0
}

static mut INPUT: [u8; 4096] = [0; 4096];
#[unsafe(no_mangle)]
pub extern "C" fn input() -> *mut u8 {
    std::ptr::addr_of_mut!(INPUT).cast()
}
#[unsafe(no_mangle)]
pub extern "C" fn compile(len: u32) -> u64 {
    if len > 4096 {
        return 0;
    }
    // One synchronous host write before this call, no shared WASM memory.
    let data = unsafe { std::slice::from_raw_parts(input(), len as usize) };
    let Ok(source) = std::str::from_utf8(data) else {
        return 0;
    };
    wat::parse_str(source).map_or(0, emit)
}
