//! Windows' performance counters, the same ones Task Manager shows.

use std::{collections::BTreeMap, rc::Rc};
use windows::{Win32::System::Performance::*, core::PCWSTR};

/// A set of counters that are all measured at the same moments.
pub struct Counters(Rc<Query>);

/// Keeps its query open for as long as it exists.
pub struct Counter(PDH_HCOUNTER, #[allow(dead_code)] Rc<Query>);

struct Query(PDH_HQUERY);

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.0) };
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        unsafe { PdhRemoveCounter(self.0) };
    }
}

impl Counters {
    pub fn new() -> Option<Self> {
        let mut query = Default::default();
        (unsafe { PdhOpenQueryW(None, 0, &mut query) } == 0).then(|| Self(Rc::new(Query(query))))
    }

    /// `path` uses the English names, which work on every Windows language.
    pub fn add(&self, path: PCWSTR) -> Option<Counter> {
        let mut counter = Default::default();
        (unsafe { PdhAddEnglishCounterW(self.0.0, path, 0, &mut counter) } == 0)
            .then(|| Counter(counter, self.0.clone()))
    }

    /// Rates cover the time between the last two calls.
    pub fn collect(&self) -> bool {
        unsafe { PdhCollectQueryData(self.0.0) == 0 }
    }
}

impl Counter {
    pub fn value(&self) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        unsafe {
            (PdhGetFormattedCounterValue(self.0, FORMAT, None, &mut value) == 0)
                .then_some(value.Anonymous.doubleValue)
        }
    }

    /// The value for each instance, such as each disk, without the totals.
    pub fn each(&self) -> Option<BTreeMap<String, f64>> {
        type Item = PDH_FMT_COUNTERVALUE_ITEM_W;
        let (mut bytes, mut count) = (0, 0);
        unsafe {
            if PdhGetFormattedCounterArrayW(self.0, FORMAT, &mut bytes, &mut count, None) != PDH_MORE_DATA {
                return None;
            }
            // The names are stored after the items, in the same buffer.
            let mut items = vec![Item::default(); (bytes as usize).div_ceil(size_of::<Item>())];
            let to = Some(items.as_mut_ptr());
            if PdhGetFormattedCounterArrayW(self.0, FORMAT, &mut bytes, &mut count, to) != 0 {
                return None;
            }
            let value = |i: &Item| {
                let name = i.szName.to_string().ok()?;
                let valid = matches!(i.FmtValue.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA);
                (valid && !name.ends_with("_Total")).then_some((name, i.FmtValue.Anonymous.doubleValue))
            };
            Some(items[..count as usize].iter().filter_map(value).collect())
        }
    }
}

/// PDH_FMT_NOCAP100, which the windows crate leaves out.
const NOCAP100: u32 = 0x8000;
/// Uncapped, because a process can use more than one core.
const FORMAT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100);
