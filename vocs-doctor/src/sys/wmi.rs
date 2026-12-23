//! Questions to WMI, for what has no better source.

use super::{Got, Missing, com};
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE, SAFEARRAY,
};
use windows::Win32::System::Ole::{SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_I2, VT_I4, VT_NULL, VT_UI1,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WbemLocator,
};
use windows::core::BSTR;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    /// Unsigned numbers of 32 bits arrive as signed ones.
    Number(i64),
    /// Also how numbers of 64 bits arrive.
    Text(String),
    List(Vec<i64>),
}

impl Value {
    pub fn text(&self) -> &str {
        match self {
            Self::Text(t) => t,
            _ => "",
        }
    }

    pub fn number(&self) -> Option<u64> {
        match self {
            Self::Number(n) if *n < 0 => Some(*n as u32 as u64),
            Self::Number(n) => Some(*n as u64),
            Self::Text(t) => t.parse().ok(),
            _ => None,
        }
    }

    pub fn bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn list(&self) -> &[i64] {
        match self {
            Self::List(l) => l,
            _ => &[],
        }
    }
}

/// The values of `fields` for every object of `class`, in the same order.
pub fn read<const N: usize>(
    namespace: &str,
    class: &str,
    fields: [&str; N],
    patience: Duration,
) -> Got<Vec<[Value; N]>> {
    com();
    let begin = Instant::now();
    let mut out = Vec::new();
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let none = BSTR::new();
        // 0x80: gives up on a service that does not answer.
        let server = locator.ConnectServer(
            &BSTR::from(namespace),
            &none,
            &none,
            &none,
            0x80,
            &none,
            None,
        )?;
        const WINNT: u32 = 10;
        CoSetProxyBlanket(
            &server,
            WINNT,
            0,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        let query = format!("SELECT {} FROM {class}", fields.join(","));
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let rows = server.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), flags, None)?;
        loop {
            let left = patience.saturating_sub(begin.elapsed()).as_millis() as i32;
            let (mut row, mut count) = ([None::<IWbemClassObject>], 0);
            let status = rows.Next(left, &mut row, &mut count);
            const TIMED_OUT: i32 = 0x0004_0004;
            if status.0 == TIMED_OUT {
                return Err(Missing::Failed("Windows took too long to answer".into()));
            }
            status.ok()?;
            let Some(row) = row[0].take().filter(|_| count > 0) else { break };
            out.push(fields.map(|name| get(&row, name)));
        }
    }
    Ok(out)
}

unsafe fn get(row: &IWbemClassObject, name: &str) -> Value {
    let name = super::Wide::new(name);
    let mut value = VARIANT::default();
    unsafe {
        if row.Get(name.as_pcwstr(), 0, &mut value, None, None).is_err() {
            return Value::Null;
        }
        decode(&value)
    }
}

unsafe fn decode(v: &VARIANT) -> Value {
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        match inner.vt {
            VT_NULL => Value::Null,
            VT_BOOL => Value::Bool(inner.Anonymous.boolVal.as_bool()),
            VT_I4 => Value::Number(inner.Anonymous.lVal as i64),
            VT_I2 => Value::Number(inner.Anonymous.iVal as i64),
            VT_UI1 => Value::Number(inner.Anonymous.bVal as i64),
            VT_BSTR => Value::Text(inner.Anonymous.bstrVal.to_string()),
            kind if kind.0 & VT_ARRAY.0 != 0 => {
                numbers(inner.Anonymous.parray, VARENUM(kind.0 & !VT_ARRAY.0))
            }
            _ => Value::Null,
        }
    }
}

unsafe fn numbers(array: *const SAFEARRAY, kind: VARENUM) -> Value {
    unsafe {
        let (Ok(first), Ok(last)) = (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1))
        else {
            return Value::Null;
        };
        let mut out = Vec::new();
        for i in first..=last {
            let number = match kind {
                VT_I4 => element::<i32>(array, i).map(i64::from),
                VT_I2 => element::<i16>(array, i).map(i64::from),
                VT_UI1 => element::<u8>(array, i).map(i64::from),
                _ => None,
            };
            out.extend(number);
        }
        Value::List(out)
    }
}

unsafe fn element<T: Default>(array: *const SAFEARRAY, index: i32) -> Option<T> {
    let mut value = T::default();
    unsafe { SafeArrayGetElement(array, &index, (&raw mut value).cast()) }.ok()?;
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATIENCE: Duration = Duration::from_secs(20);

    #[test]
    fn values_as_wmi_hands_them_over() {
        assert_eq!(Value::Number(-1).number(), Some(4_294_967_295), "how WMI says never");
        assert_eq!(Value::Text("1047434096640".into()).number(), Some(1_047_434_096_640));
        assert_eq!(Value::Text("x".into()).number(), None);
        assert_eq!((Value::Null.text(), Value::Null.bool()), ("", None));
        assert_eq!(Value::Bool(false).bool(), Some(false));
    }

    #[test]
    fn asks_this_pc() {
        let fields = ["Caption", "BuildNumber", "ProductType", "MUILanguages", "NoSuchField"];
        let rows = read("root/cimv2", "Win32_OperatingSystem", fields, PATIENCE);
        // A field that does not exist is an error for the whole question.
        assert!(matches!(rows, Err(Missing::Failed(_))), "{rows:?}");
        let fields = ["Caption", "BuildNumber", "ProductType", "Primary"];
        let rows = read("root/cimv2", "Win32_OperatingSystem", fields, PATIENCE).unwrap();
        let [caption, build, kind, primary] = &rows[0];
        assert!(caption.text().contains("Windows"), "{caption:?}");
        assert!(build.number().unwrap() >= 10_240);
        assert!((1..=3).contains(&kind.number().unwrap()));
        assert_eq!(primary.bool(), Some(true));
    }

    #[test]
    fn lists_and_missing_classes() {
        let rows = read("root/cimv2", "Win32_BIOS", ["BiosCharacteristics"], PATIENCE).unwrap();
        assert!(rows[0][0].list().len() > 1, "{rows:?}");
        assert!(read("root/cimv2", "Win32_NoSuchThing", ["Name"], PATIENCE).is_err());
        assert!(read("root/no-such-namespace", "X", ["Name"], PATIENCE).is_err());
    }
}
