//! What this app reads, next to what Windows' own tools say about the same PC.

use doctor::model::happenings::{self, What};
use doctor::model::scan::DAYS;
use doctor::sys::{devices, drives, machine::Machine, net::Net, power, security, services};
use serde_json::Value;
use std::process::Command;
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(20);

/// Runs a script that puts what it finds into `$o`, and hands that over.
fn ask(script: &str) -> Value {
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue'; $ProgressPreference='SilentlyContinue'; \
         [Console]::OutputEncoding=[Text.Encoding]::UTF8; $o=@{{}}; {script}; \
         ConvertTo-Json $o -Compress -Depth 4"
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .expect("PowerShell starts");
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{e} in {text}"))
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim()
}

/// PowerShell unpacks lists of one.
fn list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(all) => all.clone(),
        Value::Null => Vec::new(),
        one => vec![one.clone()],
    }
}

#[test]
fn the_parts_of_this_pc() {
    let w = ask("$b=Get-CimInstance Win32_BIOS; $o.bios=$b.SMBIOSBIOSVersion; \
         $m=Get-CimInstance Win32_BaseBoard; $o.board=$m.Product; \
         $s=Get-CimInstance Win32_ComputerSystem; $o.model=$s.Model; $o.memory=$s.TotalPhysicalMemory; \
         $o.modules=@(Get-CimInstance Win32_PhysicalMemory | ForEach-Object { \
             @{bytes=$_.Capacity; speed=$_.ConfiguredClockSpeed; part=\"$($_.PartNumber)\".Trim()} }); \
         $p=@(Get-CimInstance Win32_Processor)[0]; $o.cpu=$p.Name; $o.cores=$p.NumberOfCores; \
         $o.threads=$p.NumberOfLogicalProcessors; \
         $v=Get-CimInstance Win32_OperatingSystem; $o.build=[int]$v.BuildNumber; \
         $o.up=((Get-Date)-$v.LastBootUpTime).TotalSeconds");
    let m = Machine::read();
    let h = &m.hardware;
    assert_eq!(h.bios, text(&w["bios"]));
    assert_eq!(h.board, text(&w["board"]));
    assert_eq!(h.model, text(&w["model"]));
    assert_eq!(Some(m.memory), w["memory"].as_u64());
    assert_eq!(m.cpu.name, text(&w["cpu"]));
    assert_eq!(m.cpu.logical.len() as u64, w["threads"].as_u64().unwrap());
    assert_eq!(u64::from(m.cpu.cores), w["cores"].as_u64().unwrap());
    assert_eq!(u64::from(m.windows.build), w["build"].as_u64().unwrap());
    let modules = list(&w["modules"]);
    assert_eq!(h.modules.len(), modules.len());
    for (ours, theirs) in h.modules.iter().zip(&modules) {
        assert_eq!(Some(ours.bytes), theirs["bytes"].as_u64());
        // Virtual machines have memory without a speed or a maker.
        if let Some(speed) = theirs["speed"].as_u64() {
            assert_eq!(u64::from(ours.speed), speed);
            assert_eq!(ours.part, text(&theirs["part"]));
        }
    }
    let now = doctor::sys::now();
    let up = (now - m.booted) as f64 / doctor::sys::TICKS_PER_SEC as f64;
    // Both count from the clock at the start, which is set right a little later.
    assert!((up - w["up"].as_f64().unwrap()).abs() < 120.0, "{up} and {}", w["up"]);
}

#[test]
fn drives_volumes_and_devices() {
    let w = ask(
        "$o.drives=@(Get-CimInstance Win32_DiskDrive | Where-Object Size | ForEach-Object { \
             @{index=$_.Index; model=\"$($_.Model)\".Trim(); firmware=\"$($_.FirmwareRevision)\".Trim(); bytes=$_.Size} }); \
         $o.volumes=@(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | ForEach-Object { \
             @{letter=$_.DeviceID; total=$_.Size; free=$_.FreeSpace; fs=$_.FileSystem} }); \
         $o.problems=@(Get-PnpDevice -PresentOnly | Where-Object { [int]$_.ConfigManagerErrorCode -ne 0 } | \
             ForEach-Object { @{id=$_.InstanceId; code=[int]$_.ConfigManagerErrorCode} })",
    );
    let own = drives::list();
    for theirs in list(&w["drives"]) {
        let index = theirs["index"].as_u64().unwrap() as u32;
        let ours = own.iter().find(|d| d.index == index).unwrap_or_else(|| panic!("no {theirs}"));
        // Windows shortens long names here, and has its own ones for virtual drives.
        let model = text(&theirs["model"]);
        let same = model.starts_with(ours.model.get(..16).unwrap_or(&ours.model));
        assert!(same || model.contains("Virtual"), "{ours:?} {model}");
        // It counts whole cylinders, so it always says a little less.
        let bytes = theirs["bytes"].as_u64().unwrap();
        assert!(ours.bytes >= bytes && ours.bytes - bytes < 20_000_000, "{ours:?} {bytes}");
    }
    let volumes = drives::volumes();
    for theirs in list(&w["volumes"]).iter().filter(|v| v["total"].as_u64() > Some(0)) {
        let ours = volumes.iter().find(|v| v.letter == text(&theirs["letter"])).expect("listed");
        assert_eq!(Some(ours.total), theirs["total"].as_u64());
        assert_eq!(ours.file_system, text(&theirs["fs"]));
        // Others are writing meanwhile.
        let free = theirs["free"].as_u64().unwrap();
        assert!(ours.free.abs_diff(free) < 4 << 30, "{ours:?} {free}");
    }
    let mut theirs: Vec<(String, u64)> = list(&w["problems"])
        .iter()
        .map(|d| (text(&d["id"]).to_uppercase(), d["code"].as_u64().unwrap()))
        .collect();
    let mut ours: Vec<(String, u64)> = devices::list()
        .unwrap()
        .iter()
        .filter_map(|d| Some((d.id.to_uppercase(), u64::from(d.problem?))))
        .collect();
    theirs.sort();
    ours.sort();
    assert_eq!(ours, theirs);
}

#[test]
fn the_network() {
    let w = ask("$o.cards=@(Get-NetAdapter -Physical | ForEach-Object { \
             @{name=$_.Name; up=($_.Status -eq 'Up'); bps=$_.ReceiveLinkSpeed} }); \
         $r=Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object { $_.RouteMetric+$_.InterfaceMetric } | \
             Select-Object -First 1; $o.gateway=$r.NextHop; \
         $o.dns=@((Get-DnsClientServerAddress -InterfaceIndex $r.ifIndex).ServerAddresses)");
    let net = Net::read().unwrap();
    for card in list(&w["cards"]) {
        let ours = net.adapters.iter().find(|a| a.name == text(&card["name"]));
        let ours = ours.unwrap_or_else(|| panic!("no {card}"));
        assert!(ours.hardware, "{ours:?}");
        assert_eq!(Some(ours.up), card["up"].as_bool(), "{ours:?}");
        if ours.up {
            assert_eq!(Some(ours.link_bps), card["bps"].as_u64(), "{ours:?}");
        }
    }
    let gateway = text(&w["gateway"]);
    if gateway.is_empty() {
        return;
    }
    let main = net.main().expect("there is a way out");
    assert!(main.gateways.iter().any(|g| g.to_string() == gateway), "{main:?} {gateway}");
    // Local addresses carry the number of the card here, and not there.
    let plain = |s: &str| s.split('%').next().unwrap_or("").to_lowercase();
    let ours: Vec<String> = main.dns.iter().map(|d| plain(&d.to_string())).collect();
    for server in list(&w["dns"]) {
        let server = plain(text(&server));
        // Windows lists these when there is none.
        if !server.starts_with("fec0:") {
            assert!(ours.contains(&server), "{server} is not in {ours:?}");
        }
    }
}

#[test]
fn security_and_power() {
    let w = ask(
        "$d=Get-MpComputerStatus; $o.defender=@{mode=\"$($d.AMRunningMode)\"; real=$d.RealTimeProtectionEnabled; \
             on=$d.AntivirusEnabled; age=$d.AntivirusSignatureAge}; \
         $o.fire=@{}; Get-NetFirewallProfile -PolicyStore ActiveStore | ForEach-Object { \
             $o.fire[\"$($_.Name)\"]=(\"$($_.Enabled)\" -eq 'True') }; \
         $o.plan=\"$(powercfg.exe /getactivescheme)\"",
    );
    let there = &w["defender"];
    if let Ok(d) = security::defender(PATIENCE)
        && !text(&there["mode"]).is_empty()
    {
        assert_eq!(d.mode, text(&there["mode"]));
        assert_eq!(
            (Some(d.enabled), Some(d.real_time)),
            (there["on"].as_bool(), there["real"].as_bool())
        );
        assert_eq!(Some(u64::from(d.signatures_age)), there["age"].as_u64());
    }
    let fire = security::firewall().unwrap();
    for (name, ours) in
        [("Domain", fire.domain), ("Private", fire.private), ("Public", fire.public)]
    {
        if let Some(theirs) = w["fire"][name].as_bool() {
            assert_eq!(ours, theirs, "{name}");
        }
    }
    let plan = power::read().unwrap().plan;
    assert!(
        text(&w["plan"]).to_lowercase().contains(&plan.id.to_lowercase()),
        "{plan:?} {}",
        w["plan"]
    );
}

#[test]
fn what_happened_and_what_runs() {
    let w = ask(&format!(
        "$from=(Get-Date).AddDays(-{DAYS}); \
         $o.screens=@(Get-WinEvent -FilterHashtable @{{LogName='System'; \
             ProviderName='Microsoft-Windows-WER-SystemErrorReporting'; Id=1001; StartTime=$from}}).Count; \
         $o.services=@(Get-CimInstance Win32_Service | ForEach-Object {{ @($_.Name, ($_.State -eq 'Running')) -join '|' }})"
    ));
    let read = happenings::read(DAYS).unwrap();
    let screens = read.iter().filter(|h| matches!(h.what, What::BlueScreen { .. })).count();
    assert_eq!(Some(screens as u64), w["screens"].as_u64());
    let ours = services::list().unwrap();
    let ours: Vec<_> = ours.iter().filter(|s| !s.kernel).collect();
    let theirs = list(&w["services"]);
    let (mut missing, mut other) = (Vec::new(), Vec::new());
    for service in &theirs {
        let (name, running) = text(service).rsplit_once('|').unwrap();
        match ours.iter().find(|s| s.name.eq_ignore_ascii_case(name)) {
            None => missing.push(name.to_owned()),
            Some(s) if s.running != (running == "True") => other.push(name.to_owned()),
            Some(_) => {}
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
    // Some start and stop all the time, also between the two looks.
    assert!(other.len() <= theirs.len() / 20, "{other:?}");
}
