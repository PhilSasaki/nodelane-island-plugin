//! EDIFIER X5 Pro 的 BLE 设备状态帧。型号与实测记录见
//! <https://github.com/maniacx/BudsLink/pull/76#issuecomment-5317681894>。
//! 帧字段参考 BudsLink 663e7d1 的 edifierBudsSocket.js，
//! 单耳在位标志参考 TIANLI0/EncoDeck 93637fd 的 EdifierTwsTests。
//! <https://github.com/silverpoetry/HyperEars/pull/54> 记录了另一型号的盒状态。
//! X5 Pro 实测查询中无盒读数时为 3、有盒读数时为 2，尚未验证独立入仓通知。

use crate::model::{DeviceParts, PartBattery};

pub(super) const COMPANY: u16 = 0x07e0;
const STATE: u8 = 0xf2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Status {
    pub(super) parts: DeviceParts,
    pub(super) peer: u8,
    pub(super) flag: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protocol {
    V2,
    V2Masked,
}

impl Protocol {
    // Windows 已分离 CompanyId。厂家数据内嵌的是经典蓝牙地址，顺序与显示一致。
    pub(super) fn advertised(data: &[u8], classic: u64) -> Option<Self> {
        if !(1..0xffff_ffff_ffff).contains(&classic) {
            return None;
        }
        let variant = data.strip_prefix(&classic.to_be_bytes()[2..])?;
        match variant {
            [2, 0] => Some(Self::V2),
            [2, 0x10] => Some(Self::V2Masked),
            _ => None,
        }
    }

    pub(super) fn request(self) -> &'static [u8] {
        // V2 两种格式的空载荷查询相同。末字节为前五字节之和的低八位。
        &[0xaa, 0xec, STATE, 0, 0, 0x88]
    }

    fn status(self, payload: &[u8]) -> Option<Status> {
        let mask = match self {
            Self::V2 => 0,
            Self::V2Masked => 0xa5,
        };
        let peer = payload[0] ^ mask;
        if !(1..=3).contains(&peer) {
            return None;
        }
        let part = |index: usize| {
            let battery = *payload.get(index)? ^ mask;
            (1..=100).contains(&battery).then_some(PartBattery {
                battery,
                // 设备状态中的充电标志没有区分部件。
                charging: None,
            })
        };
        let parts = DeviceParts {
            left: if peer == 2 { None } else { part(1) },
            right: if peer == 1 { None } else { part(2) },
            case: part(3),
        };
        let flag = payload.get(4).map(|b| *b ^ mask);
        (!parts.is_empty() || matches!(flag, Some(1..=3))).then_some(Status { parts, peer, flag })
    }
}

// 5 字节头、3 至 6 字节状态、1 字节校验和。只缓存未完成的一帧。
pub(super) struct Decoder {
    protocol: Protocol,
    frame: [u8; 12],
    used: usize,
}

impl Decoder {
    pub(super) fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            frame: [0; 12],
            used: 0,
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) -> Option<DeviceParts> {
        // 通知合包时，末尾的纯状态提示不能覆盖本次查询已经收到的有效电量。
        self.decode(bytes, |s| (!s.parts.is_empty()).then_some(s.parts))
    }

    pub(super) fn push_status(&mut self, bytes: &[u8]) -> Option<Status> {
        self.decode(bytes, Some)
    }

    fn decode<T>(&mut self, bytes: &[u8], select: impl Fn(Status) -> Option<T>) -> Option<T> {
        // 单个 GATT 属性值至多 512 字节。丢包时不能继续拼接半帧。
        if bytes.len() > 512 {
            self.used = 0;
            return None;
        }
        let mut latest = None;
        for &byte in bytes {
            self.frame[self.used] = byte;
            self.used += 1;
            while self.used >= 5 {
                // 短帧保留到下一次通知。长度或校验错误只跳过一字节，防止吞掉下一个帧头。
                let mut consumed = 1;
                if let [0xbb | 0xcc, 0xec, STATE, 0, size @ 3..=6] = self.frame[..5] {
                    let end = 5 + usize::from(size);
                    if self.used <= end {
                        break;
                    }
                    let sum = self.frame[..end]
                        .iter()
                        .copied()
                        .fold(0u8, u8::wrapping_add);
                    if sum == self.frame[end] {
                        if let Some(status) = self.protocol.status(&self.frame[5..end]) {
                            latest = select(status).or(latest);
                        }
                        consumed = end + 1;
                    }
                }
                self.frame.copy_within(consumed..self.used, 0);
                self.used -= consumed;
            }
        }
        latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(battery: u8) -> Option<PartBattery> {
        Some(PartBattery {
            battery,
            charging: None,
        })
    }

    fn state(payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0xbb, 0xec, 0xf2, 0, payload.len() as u8];
        frame.extend_from_slice(payload);
        frame.push(frame.iter().map(|&b| u16::from(b)).sum::<u16>() as u8);
        frame
    }

    #[test]
    fn exact_classic_address_and_v2_variant_are_required() {
        let address = 0x1020_3040_5060;
        let mut data = [0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 2, 0];
        assert_eq!(Protocol::advertised(&data, address), Some(Protocol::V2));
        data[7] = 0x10;
        assert_eq!(
            Protocol::advertised(&data, address),
            Some(Protocol::V2Masked)
        );
        for other in [address + 1, 0x6050_4030_2010, address | (1 << 48)] {
            assert_eq!(Protocol::advertised(&data, other), None);
        }
        assert_eq!(Protocol::advertised(&data[..7], address), None);
        assert_eq!(
            Protocol::advertised(&[&data[..], &[0]].concat(), address),
            None
        );
        for variant in [[1, 0], [2, 1], [2, 0xff], [3, 0x10]] {
            data[6..].copy_from_slice(&variant);
            assert_eq!(Protocol::advertised(&data, address), None);
        }
        for invalid in [0_u64, 0xffff_ffff_ffff] {
            data[..6].copy_from_slice(&invalid.to_be_bytes()[2..]);
            data[6..].copy_from_slice(&[2, 0]);
            assert_eq!(Protocol::advertised(&data, invalid), None);
        }
    }

    #[test]
    fn v2_query_and_report_work_at_every_fragment_boundary() {
        for variant in [Protocol::V2, Protocol::V2Masked] {
            assert_eq!(variant.request(), &[0xaa, 0xec, 0xf2, 0, 0, 0x88]);
        }
        // BudsLink 记录的状态 03 3b 3c 00 03 11，左右耳 59% / 60%，盒未连接。
        let report = [
            0xbb, 0xec, 0xf2, 0, 6, 0xa6, 0x9e, 0x99, 0xa5, 0xa6, 0xb4, 0x7b,
        ];
        let expected = DeviceParts {
            left: part(59),
            right: part(60),
            case: None,
        };
        for split in 0..report.len() {
            let mut decoder = Decoder::new(Protocol::V2Masked);
            assert_eq!(decoder.push(&report[..split]), None);
            assert_eq!(decoder.push(&report[split..]), Some(expected));
            assert_eq!(decoder.push(&[]), None);
        }
        assert_eq!(Decoder::new(Protocol::V2).push(&report), None);
    }

    #[test]
    fn bd01_reports_keep_peer_and_case_flag_at_every_fragment_boundary() {
        // 本机三次独立的 F2 应答，不能据此假设设备会主动推送入仓事件。
        for (tail, left, right, case, flag) in [
            ([0xef, 0xf3, 0xa5, 0xa6, 0xb4, 0x26], 74, 86, None, 3),
            ([0xe1, 0xeb, 0xe9, 0xa7, 0xb4, 0x55], 68, 78, part(76), 2),
            ([0xe7, 0xe8, 0xe9, 0xa7, 0xb4, 0x58], 66, 77, part(76), 2),
        ] {
            let mut report = vec![0xbb, 0xec, 0xf2, 0, 6, 0xa6];
            report.extend(tail);
            let expected = Status {
                parts: DeviceParts {
                    left: part(left),
                    right: part(right),
                    case,
                },
                peer: 3,
                flag: Some(flag),
            };
            for split in 0..report.len() {
                let mut decoder = Decoder::new(Protocol::V2Masked);
                assert_eq!(decoder.push_status(&report[..split]), None);
                assert_eq!(decoder.push_status(&report[split..]), Some(expected));
            }
            assert_eq!(
                Decoder::new(Protocol::V2Masked).push(&report),
                Some(expected.parts)
            );
            assert_eq!(Decoder::new(Protocol::V2).push_status(&report), None);
        }
    }

    #[test]
    fn hints_require_valid_peer_flag_and_frame_and_never_complete_a_query() {
        let mut stream = Decoder::new(Protocol::V2);
        let mut query = Decoder::new(Protocol::V2);
        for (peer, missing, flag) in [(1, 0xff, 1), (2, 0xff, 2), (3, 0, 3)] {
            let mut hint = state(&[peer, 0, missing, 0, flag]);
            let status = stream.push_status(&hint).unwrap();
            assert!(status.parts.is_empty());
            assert_eq!((status.peer, status.flag), (peer, Some(flag)));
            assert_eq!(query.push(&hint), None);
            let combined = [state(&[3, 75, 86, 76]), hint.clone()].concat();
            assert_eq!(query.push(&combined).unwrap().case, part(76));
            *hint.last_mut().unwrap() ^= 1;
            assert_eq!(stream.push_status(&hint), None);
        }
        for payload in [
            &[3, 0, 0, 0][..],
            &[0, 0, 0, 0, 1],
            &[4, 0, 0, 0, 1],
            &[3, 0, 0, 0, 0],
            &[3, 0, 0, 0, 4],
            &[3, 0, 0, 0, 1, 0, 0],
        ] {
            assert_eq!(stream.push_status(&state(payload)), None);
        }
    }

    #[test]
    fn missing_levels_do_not_change_the_reported_peer() {
        let mut stream = Decoder::new(Protocol::V2);
        for (payload, flag) in [
            (&[3, 0, 80][..], None),
            (&[3, 80, 101, 0, 0xff][..], Some(0xff)),
        ] {
            let status = stream.push_status(&state(payload)).unwrap();
            assert_eq!((status.peer, status.flag), (3, flag));
            assert_ne!(status.parts.left.is_some(), status.parts.right.is_some());
        }
    }

    #[test]
    fn keep_only_available_parts_and_never_infer_individual_charging() {
        let mut decoder = Decoder::new(Protocol::V2);
        for (payload, left, right, case) in [
            (&[3, 1, 100, 80, 1, 0x11][..], part(1), part(100), part(80)),
            (&[1, 98, 99], part(98), None, None),
            (&[2, 98, 99, 0xff], None, part(99), None),
            (&[3, 101, 0, 44], None, None, part(44)),
        ] {
            assert_eq!(
                decoder.push(&state(payload)),
                Some(DeviceParts { left, right, case })
            );
        }
        assert_eq!(decoder.push(&state(&[3, 0xff, 0, 101])), None);
        assert_eq!(decoder.push(&state(&[4, 45, 50])), None);
    }

    #[test]
    fn resynchronize_after_noise_malformed_lengths_and_invalid_checksums() {
        let mut decoder = Decoder::new(Protocol::V2);
        let good = state(&[3, 17, 85, 12]);
        // 即使校验正确，也不能将其它命令解释成电量。
        assert_eq!(
            decoder.push(&[0xbb, 0xec, 0xd0, 0, 3, 3, 10, 20, 0x9b]),
            None
        );
        for index in [0, 1, 2, 3, 4, 6, good.len() - 1] {
            let mut bad = good.clone();
            bad[index] ^= 0xff;
            assert_eq!(decoder.push(&bad), None);
        }
        assert_eq!(decoder.push(&state(&[1, 50])), None);
        assert_eq!(decoder.push(&state(&[3, 50, 50, 50, 1, 0, 0])), None);
        assert_eq!(decoder.push(&good[..6]), None);
        assert_eq!(decoder.push(&[0xbb; 513]), None);
        assert_eq!(decoder.push(&good[6..]), None);
        let noisy = [&[0xff, 0xbb, 0xec, 0xf2, 0, 6][..], &good].concat();
        assert_eq!(decoder.push(&noisy).unwrap().case, part(12));
        assert_eq!(
            decoder
                .push(&[good, state(&[3, 47, 39])].concat())
                .unwrap()
                .left,
            part(47)
        );
    }
}
