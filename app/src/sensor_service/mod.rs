// =====================================================================
//  app/src/sensor_service/mod.rs
//  ---------------------------------------------------------------------
//  一次授权、终身免 UAC 的只读 PawnIO 硬件传感器服务（LocalSystem）。
//
//  原理：
//    - PawnIO 内核设备（\\?\GLOBALROOT\Device\PawnIO）仅允许 SYSTEM/管理员打开；
//    - 用户在「设置 → 关于」点击一次启用（仅弹出一次 UAC），把受保护副本安装到
//      `%ProgramFiles%\MateInfinity Sensor` 并注册为 `MateInfinitySensor` 系统服务；
//    - 此后主程序与任务栏监控始终以普通标准用户权限运行（含开机自启，零 UAC），
//      `sysinfo_plugin` 通过只读命名管道 `\\.\pipe\MateInfinity.PawnIO.v1` 获取温度与功耗。
// =====================================================================

pub mod manage;
mod pawnio_reader;
pub mod protocol;
pub mod service;

pub use manage::{
    query_status, run_elevated_install_helper, run_elevated_uninstall_helper, trigger_install_uac,
    trigger_uninstall_uac, ServiceStatus,
};
