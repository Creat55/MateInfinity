// =====================================================================
//  app/src/sensor_service/protocol.rs
//  ---------------------------------------------------------------------
//  只读 PawnIO 硬件传感器服务的固定二进制管道协议（v1）。
//
//  安全边界：
//    - 服务端仅接受固定 8 字节的只读采样请求（want_temp / want_power 两位标志）；
//    - 服务端仅返回固定 32 字节的传感器读数（封装温度 ℃ + RAPL 功耗 W）；
//    - 不接受任何 MSR 地址、任意 IOCTL、文件或进程操作请求，零提权攻击面。
// =====================================================================

pub const SENSOR_PIPE_NAME: &str = r"\\.\pipe\MateInfinity.PawnIO.v1";

pub const PROTOCOL_MAGIC: u32 = 0x4D58_5356; // "MXSV"
pub const PROTOCOL_VERSION: u16 = 1;

pub const REQ_WANT_TEMP: u16 = 1 << 0;
pub const REQ_WANT_POWER: u16 = 1 << 1;

pub const RESP_HAS_TEMP: u16 = 1 << 0;
pub const RESP_HAS_POWER: u16 = 1 << 1;

pub const STATUS_OK: u16 = 0;
pub const STATUS_UNAVAILABLE: u16 = 1;

pub const REQ_SIZE: usize = 8;
pub const RESP_SIZE: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorRequest {
    pub want_temp: bool,
    pub want_power: bool,
}

impl SensorRequest {
    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != REQ_SIZE {
            return None;
        }
        let magic = u32::from_le_bytes(buf[0..4].try_into().ok()?);
        let version = u16::from_le_bytes(buf[4..6].try_into().ok()?);
        let flags = u16::from_le_bytes(buf[6..8].try_into().ok()?);
        if magic != PROTOCOL_MAGIC || version != PROTOCOL_VERSION {
            return None;
        }
        Some(Self {
            want_temp: (flags & REQ_WANT_TEMP) != 0,
            want_power: (flags & REQ_WANT_POWER) != 0,
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SensorResponse {
    pub status: u16,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
}

impl SensorResponse {
    pub fn encode(&self) -> [u8; RESP_SIZE] {
        let mut buf = [0u8; RESP_SIZE];
        let mut flags: u16 = 0;
        let temp_val = if let Some(t) = self.temp_c {
            flags |= RESP_HAS_TEMP;
            t
        } else {
            0.0
        };
        let power_val = if let Some(p) = self.power_w {
            flags |= RESP_HAS_POWER;
            p
        } else {
            0.0
        };
        buf[0..4].copy_from_slice(&PROTOCOL_MAGIC.to_le_bytes());
        buf[4..6].copy_from_slice(&PROTOCOL_VERSION.to_le_bytes());
        buf[6..8].copy_from_slice(&self.status.to_le_bytes());
        buf[8..10].copy_from_slice(&flags.to_le_bytes());
        // 10..16 reserved = 0
        buf[16..24].copy_from_slice(&temp_val.to_le_bytes());
        buf[24..32].copy_from_slice(&power_val.to_le_bytes());
        buf
    }

    #[cfg(test)]
    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != RESP_SIZE {
            return None;
        }
        let magic = u32::from_le_bytes(buf[0..4].try_into().ok()?);
        let version = u16::from_le_bytes(buf[4..6].try_into().ok()?);
        let status = u16::from_le_bytes(buf[6..8].try_into().ok()?);
        let flags = u16::from_le_bytes(buf[8..10].try_into().ok()?);
        if magic != PROTOCOL_MAGIC || version != PROTOCOL_VERSION {
            return None;
        }
        let temp_raw = f64::from_le_bytes(buf[16..24].try_into().ok()?);
        let power_raw = f64::from_le_bytes(buf[24..32].try_into().ok()?);
        Some(Self {
            status,
            temp_c: if (flags & RESP_HAS_TEMP) != 0 { Some(temp_raw) } else { None },
            power_w: if (flags & RESP_HAS_POWER) != 0 { Some(power_raw) } else { None },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_sensor_response() {
        let resp = SensorResponse {
            status: STATUS_OK,
            temp_c: Some(54.5),
            power_w: Some(28.75),
        };
        let encoded = resp.encode();
        let decoded = SensorResponse::decode(&encoded).unwrap();
        assert_eq!(decoded.status, STATUS_OK);
        assert_eq!(decoded.temp_c, Some(54.5));
        assert_eq!(decoded.power_w, Some(28.75));
    }

    #[test]
    fn reject_bad_magic_request() {
        let mut bad = [0u8; REQ_SIZE];
        bad[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        assert!(SensorRequest::decode(&bad).is_none());
    }
}
