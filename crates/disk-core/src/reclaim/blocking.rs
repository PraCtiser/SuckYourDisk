use windows::{core::*,Win32::{System::RestartManager::*,Foundation::*}};
pub fn holders(paths:&[String])->Result<Vec<(u32,u64)>>{unsafe{
let mut session=0;let mut key=[0;33];RmStartSession(&mut session,None,PWSTR(key.as_mut_ptr())).ok()?;
let result=(||{let w:Vec<_>=paths.iter().map(|s|crate::volume::wide(s)).collect();let names:Vec<_>=w.iter().map(|p|PCWSTR(p.as_ptr())).collect();
RmRegisterResources(session,Some(&names),None,None).ok()?;
let(mut need,mut count,mut reason)=(0,0,0);let e=RmGetList(session,&mut need,&mut count,None,&mut reason);if e!=ERROR_MORE_DATA{e.ok()?;return Ok(vec![])}
let mut list=vec![RM_PROCESS_INFO::default();need as usize];count=need;
RmGetList(session,&mut need,&mut count,Some(list.as_mut_ptr()),&mut reason).ok()?;
Ok(list[..count as usize].iter().map(|r|{let p=r.Process;let t=p.ProcessStartTime;(p.dwProcessId,(t.dwHighDateTime as u64)<<32|t.dwLowDateTime as u64)}).collect())})();
let _=RmEndSession(session);result}}