//! The Windows event log: what programs, drivers and Windows itself wrote down.

use super::xml::{Tags, unescape};
use super::{Got, Missing, Wide, filetime_of, is_elevated};
use windows::Win32::Foundation::{ERROR_EVT_CHANNEL_NOT_FOUND, ERROR_NO_MORE_ITEMS};
use windows::Win32::System::EventLog::{
    EVT_HANDLE, EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection,
    EvtRender, EvtRenderEventXml,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub provider: String,
    pub id: u32,
    /// 1 critical, 2 error, 3 warning, 4 information.
    pub level: u8,
    /// FILETIME.
    pub at: i64,
    /// In order. Older programs give their values no names.
    pub data: Vec<(String, String)>,
}

impl Event {
    pub fn field(&self, name: &str) -> &str {
        self.data.iter().find(|(n, _)| n == name).map_or("", |(_, value)| value)
    }

    pub fn nth(&self, index: usize) -> &str {
        self.data.get(index).map_or("", |(_, value)| value)
    }
}

/// One source of events and the numbers that matter. No numbers means all of them.
pub struct Wanted<'a> {
    pub provider: &'a str,
    pub ids: &'a [u32],
}

struct Log(EVT_HANDLE);

impl Drop for Log {
    fn drop(&mut self) {
        unsafe {
            let _ = EvtClose(self.0);
        }
    }
}

/// A sample of the newest events. For a history use `visit` without a sample limit.
pub fn read(log: &str, wanted: &[Wanted<'_>], days: u32, most: usize) -> Got<Vec<Event>> {
    let mut out = Vec::new();
    visit(log, wanted, days, most, |event| out.push(event))?;
    Ok(out)
}

/// Process events as Windows supplies them, without keeping all their raw fields in memory.
pub(crate) fn visit(
    log: &str,
    wanted: &[Wanted<'_>],
    days: u32,
    most: usize,
    mut receive: impl FnMut(Event),
) -> Got<()> {
    let query = Wide::new(query(log, wanted, days));
    let flags = EvtQueryChannelPath.0 | EvtQueryReverseDirection.0;
    let found = unsafe { EvtQuery(None, PCWSTR::null(), query.as_pcwstr(), flags) };
    let results = match found {
        Ok(handle) => Log(handle),
        // Not every Windows has every log.
        Err(e) if e.code() == ERROR_EVT_CHANNEL_NOT_FOUND.to_hresult() => {
            return Err(Missing::Failed("this Windows does not keep that log".into()));
        }
        Err(e) => return Err(e.into()),
    };
    let mut seen = 0;
    let mut handles = [0isize; 64];
    let mut buffer = vec![0u16; 8192];
    loop {
        let mut count = 0;
        match unsafe { EvtNext(results.0, &mut handles, 5000, 0, &mut count) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(e) => return Err(e.into()),
        }
        for handle in &handles[..count as usize] {
            let event = Log(EVT_HANDLE(*handle));
            if seen < most
                && let Some(event) = render(&event, &mut buffer).and_then(|xml| parse(&xml))
            {
                receive(event);
                seen += 1;
            }
        }
        if seen >= most || count == 0 {
            break;
        }
    }
    // Asked for something that only administrators may read, Windows answers "nothing there".
    if seen == 0 && !is_elevated() && !readable(log) {
        return Err(Missing::NeedsAdmin);
    }
    Ok(())
}

/// Whether there is anything in this log for us, of any kind and age.
fn readable(log: &str) -> bool {
    let (path, all) = (Wide::new(log), Wide::new("*"));
    let flags = EvtQueryChannelPath.0 | EvtQueryReverseDirection.0;
    let Ok(results) = (unsafe { EvtQuery(None, path.as_pcwstr(), all.as_pcwstr(), flags) }) else {
        return false;
    };
    let results = Log(results);
    let (mut one, mut count) = ([0isize; 1], 0);
    let found = unsafe { EvtNext(results.0, &mut one, 2000, 0, &mut count) }.is_ok() && count > 0;
    if found {
        drop(Log(EVT_HANDLE(one[0])));
    }
    found
}

/// A list of small questions. A single large one hits a limit of the event log service.
fn query(log: &str, wanted: &[Wanted<'_>], days: u32) -> String {
    let age = days as u64 * 86_400_000;
    let mut out = format!("<QueryList><Query Id=\"0\" Path=\"{log}\">");
    for w in wanted {
        let ids: Vec<String> = w.ids.iter().map(|id| format!("EventID={id}")).collect();
        let ids =
            if ids.is_empty() { String::new() } else { format!("({}) and ", ids.join(" or ")) };
        out += &format!(
            "<Select Path=\"{log}\">*[System[Provider[@Name='{}'] and {ids}\
             TimeCreated[timediff(@SystemTime) &lt;= {age}]]]</Select>",
            w.provider
        );
    }
    out + "</Query></QueryList>"
}

fn render(event: &Log, buffer: &mut Vec<u16>) -> Option<String> {
    for _ in 0..2 {
        let (mut used, mut properties) = (0, 0);
        let size = (buffer.len() * 2) as u32;
        let done = unsafe {
            let to = Some(buffer.as_mut_ptr().cast());
            EvtRender(None, event.0, EvtRenderEventXml.0, size, to, &mut used, &mut properties)
        };
        if done.is_ok() {
            return Some(super::from_wide(buffer));
        }
        if used <= size {
            return None;
        }
        buffer.resize(used as usize / 2 + 16, 0);
    }
    None
}

pub fn parse(xml: &str) -> Option<Event> {
    #[derive(PartialEq)]
    enum Part {
        System,
        Data,
        Other,
    }
    let mut out = Event::default();
    let mut part = Part::Other;
    for tag in Tags(xml) {
        match tag.name {
            "System" => part = Part::System,
            "EventData" | "UserData" => part = Part::Data,
            "RenderingInfo" => part = Part::Other,
            "Provider" if part == Part::System => {
                out.provider = tag.attribute("Name").unwrap_or_default();
            }
            "EventID" if part == Part::System => out.id = tag.text.parse().ok()?,
            "Level" if part == Part::System => out.level = tag.text.parse().unwrap_or(4),
            "TimeCreated" if part == Part::System => {
                out.at = tag.attribute("SystemTime").and_then(|t| moment(&t))?;
            }
            // The same again as raw bytes.
            "Binary" => {}
            "Data" if part == Part::Data => {
                out.data.push((tag.attribute("Name").unwrap_or_default(), clean(tag.text)));
            }
            // Events with a layout of their own name their values with the tags themselves.
            name if part == Part::Data && !tag.text.is_empty() => {
                out.data.push((name.to_owned(), clean(tag.text)));
            }
            _ => {}
        }
    }
    (out.at > 0).then_some(out)
}

/// Windows puts invisible direction marks around dates.
fn clean(text: &str) -> String {
    let text = unescape(text);
    if text.contains(['\u{200e}', '\u{200f}']) {
        text.replace(['\u{200e}', '\u{200f}'], "")
    } else {
        text
    }
}

/// `2026-12-16T02:16:28.1234567Z` as a FILETIME.
pub fn moment(text: &str) -> Option<i64> {
    let (date, time) = text.trim_end_matches('Z').split_once('T')?;
    let mut date = date.splitn(3, '-').map(|n| n.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let (whole, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut whole = whole.splitn(3, ':').map(|n| n.parse::<i64>().ok());
    let (h, m, s) = (whole.next()??, whole.next()??, whole.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1601 {
        return None;
    }
    let digits: String = fraction.chars().chain("0000000".chars()).take(7).collect();
    let ticks: i64 = digits.parse().unwrap_or(0);
    Some(filetime_of(year, month, day, h * 3600 + m * 60 + s) + ticks)
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// An event as Windows would hand it over.
    pub fn event(provider: &str, id: u32, at: i64, data: &[(&str, &str)]) -> Event {
        let data = data.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect();
        Event { provider: provider.to_owned(), id, level: 2, at, data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CRASH: &str = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'>\
        <System><Provider Name='Microsoft-Windows-WER-SystemErrorReporting' Guid='{abce}'/>\
        <EventID>1001</EventID><Version>1</Version><Level>2</Level>\
        <TimeCreated SystemTime='2026-12-15T18:16:28.5000000Z'/><EventRecordID>1</EventRecordID>\
        <Computer>PC</Computer></System><EventData>\
        <Data Name='param1'>0x0000007e (0xffffffffc0000005, 0x1, 0x2, 0x3)</Data>\
        <Data Name='param2'>C:\\A &amp; B\\1.dmp</Data><Data Name='param3'></Data></EventData></Event>";

    #[test]
    fn an_event_with_names() {
        let e = parse(CRASH).unwrap();
        assert_eq!(
            (e.provider.as_str(), e.id),
            ("Microsoft-Windows-WER-SystemErrorReporting", 1001)
        );
        assert_eq!(e.level, 2);
        assert_eq!(e.at, filetime_of(2026, 12, 15, 18 * 3600 + 16 * 60 + 28) + 5_000_000);
        assert_eq!(e.field("param2"), r"C:\A & B\1.dmp");
        assert_eq!((e.field("param3"), e.field("nothing"), e.nth(9)), ("", "", ""));
    }

    #[test]
    fn events_without_names_and_with_their_own_layout() {
        let old = "<Event><System><Provider Name='EventLog'/><EventID Qualifiers='32768'>6008\
            </EventID><Level>2</Level><TimeCreated SystemTime='2026-12-15T18:16:28Z'/></System>\
            <EventData><Data>2:12:05 AM</Data><Data>\u{200e}12/\u{200e}16/\u{200e}2026</Data>\
            <Data/><Data>77</Data><Binary>EA07</Binary></EventData></Event>";
        let e = parse(old).unwrap();
        assert_eq!(e.id, 6008);
        assert_eq!((e.nth(1), e.nth(2), e.nth(3), e.data.len()), ("12/16/2026", "", "77", 4));

        let own = "<Event><System><Provider Name='UserPnp'/><EventID>20003</EventID>\
            <TimeCreated SystemTime='2026-12-15T18:16:28Z'/></System><UserData>\
            <AddServiceID xmlns='x'><ServiceName>nvlddmkm</ServiceName><Status>0</Status>\
            </AddServiceID></UserData></Event>";
        assert_eq!(parse(own).unwrap().field("ServiceName"), "nvlddmkm");
        assert_eq!(parse("<Event><System/></Event>"), None);
    }

    #[test]
    fn moments_are_utc_with_fractions() {
        let whole = filetime_of(2026, 1, 2, 3 * 3600 + 4 * 60 + 5);
        assert_eq!(moment("2026-01-02T03:04:05Z"), Some(whole));
        assert_eq!(moment("2026-01-02T03:04:05.1Z"), Some(whole + 1_000_000));
        assert_eq!(moment("2026-01-02T03:04:05.123456789Z"), Some(whole + 1_234_567));
        for bad in ["", "2026-01-02", "2026-13-02T03:04:05Z", "aT1:2:3", "2026-01-02T03:04"] {
            assert_eq!(moment(bad), None, "{bad}");
        }
    }

    #[test]
    fn questions_are_asked_separately() {
        let q = query("System", &[Wanted { provider: "disk", ids: &[7, 51] }], 2);
        assert!(q.contains("Provider[@Name='disk'] and (EventID=7 or EventID=51) and "), "{q}");
        assert!(q.contains("&lt;= 172800000"), "{q}");
        let q = query(
            "System",
            &[Wanted { provider: "a", ids: &[] }, Wanted { provider: "b", ids: &[] }],
            1,
        );
        assert_eq!(q.matches("<Select").count(), 2);
        assert!(!q.contains("()"), "{q}");
    }

    #[test]
    fn reads_this_pc() {
        // Written at every start of Windows, and at noon.
        let wanted = [Wanted { provider: "EventLog", ids: &[6005, 6013] }];
        let events = read("System", &wanted, 3650, 5).unwrap();
        assert!(!events.is_empty() && events.len() <= 5);
        assert!(events.windows(2).all(|w| w[0].at >= w[1].at), "the newest first");
        assert!(events.iter().all(|e| e.provider == "EventLog"));
        assert!(matches!(read("No-Such-Log", &wanted, 1, 1), Err(Missing::Failed(_))));
    }

    #[test]
    fn a_log_for_administrators_says_so() {
        let wanted = [Wanted { provider: "Microsoft-Windows-Security-Auditing", ids: &[] }];
        let result = read("Security", &wanted, 3650, 1);
        assert_eq!(matches!(result, Err(Missing::NeedsAdmin)), !is_elevated(), "{result:?}");
    }
}
