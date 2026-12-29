//! Which earlier picture a picture is built on, read from its first bytes, and from that
//! whether it can be shown: a picture built on one that never arrived whole is smeared.
//!
//! After chiaki-ng (`lib/src/bitstream.c` and the reference list of `lib/src/videoreceiver.c`,
//! AGPL-3.0-only), which reads no more of a PS5's stream than it needs: this is not a parser for
//! any H.264 or H.265 stream. Told which frames were lost, a PS5 repairs the picture with a small
//! one that is built on an older picture the client still has, in place of a whole new one.
//! chiaki-ng's rewriting of a picture onto another reference is left out: it keeps the picture
//! moving at the price of small errors, and here a picture is shown clean or not at all.

use std::collections::VecDeque;

/// How many shown pictures are remembered, as chiaki-ng does.
const KEPT: usize = 16;

/// The first bits of a NAL unit's payload, with the bytes that only guard against start codes
/// taken out.
struct Bits {
    d: Vec<u8>,
    at: usize,
}

impl Bits {
    /// `nal`: from the first payload byte on. No header read here is longer than `most` bytes.
    fn new(nal: &[u8], most: usize) -> Self {
        let mut d = Vec::with_capacity(most);
        let mut zeros = 0;
        for &b in nal {
            if d.len() == most {
                break;
            }
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            d.push(b);
        }
        Bits { d, at: 0 }
    }

    fn u(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.d.get(self.at / 8)?;
            v = v << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(v)
    }

    /// Skips bits that may be more than fit a number.
    fn skip(&mut self, n: usize) -> Option<()> {
        self.at += n;
        (self.at <= self.d.len() * 8).then_some(())
    }

    /// An unsigned Exp-Golomb number.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.u(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.u(zeros)?)
    }
}

/// The NAL unit a start code within the first bytes leads to: its first byte's place.
fn first_nal(data: &[u8]) -> Option<usize> {
    let end = data.len().min(72);
    (0..end.saturating_sub(3)).find(|&i| data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1).map(|i| i + 3)
}

/// From a stream's header (its parameter sets): how many bits its pictures count themselves
/// with, less four. `None`: not a header this reads.
pub fn header(hevc: bool, data: &[u8]) -> Option<u32> {
    if hevc {
        header_h265(data)
    } else {
        header_h264(data)
    }
}

fn header_h264(data: &[u8]) -> Option<u32> {
    let at = first_nal(data)?;
    if data.get(at)? & 0x1f != 7 {
        return None;
    }
    let mut b = Bits::new(&data[at + 1..], 64);
    let profile = b.u(8)?;
    b.u(8)?; // constraint_set_flags, reserved_zero_2bits
    b.u(8)?; // level_idc
    b.ue()?; // seq_parameter_set_id
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        if b.ue()? == 3 {
            b.u(1)?; // separate_colour_plane_flag
        }
        b.ue()?; // bit_depth_luma_minus8
        b.ue()?; // bit_depth_chroma_minus8
        b.u(1)?; // qpprime_y_zero_transform_bypass_flag
        if b.u(1)? == 1 {
            return None; // seq_scaling_matrix_present_flag
        }
    }
    b.ue().filter(|v| *v <= 12) // log2_max_frame_num_minus4
}

fn header_h265(data: &[u8]) -> Option<u32> {
    // The sequence's parameters come second, behind the video's.
    let mut from = 0;
    let at = loop {
        let at = from + first_nal(&data[from..])?;
        match data.get(at)? >> 1 & 0x3f {
            32 => from = at + 2,
            33 => break at,
            _ => return None,
        }
    };
    let mut b = Bits::new(data.get(at + 2..)?, 96);
    b.u(4)?; // sps_video_parameter_set_id
    b.u(3)?; // sps_max_sub_layers_minus1
    b.u(1)?; // sps_temporal_id_nesting_flag
    // general_profile_space to general_level_idc
    b.skip(2 + 1 + 5 + 32 + 4 + 43 + 1 + 8)?;
    b.ue()?; // sps_seq_parameter_set_id
    if b.ue()? == 3 {
        b.u(1)?; // separate_colour_plane_flag
    }
    b.ue()?; // pic_width_in_luma_samples
    b.ue()?; // pic_height_in_luma_samples
    if b.u(1)? == 1 {
        // conformance_window_flag
        for _ in 0..4 {
            b.ue()?;
        }
    }
    b.ue()?; // bit_depth_luma_minus8
    b.ue()?; // bit_depth_chroma_minus8
    b.ue().filter(|v| *v <= 12) // log2_max_pic_order_cnt_lsb_minus4
}

/// What a picture's first slice says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slice {
    /// Built on no other picture.
    Whole,
    /// Built on the picture this many before the one before it (0: the one before it); `None`:
    /// the picture does not say here, which is the one before it for all a PS5 was seen to send.
    Built(Option<u32>),
    /// Of a kind a PS5 does not send.
    Other,
}

/// `log2`: what [`header`] gave. `None`: not a picture this reads.
pub fn slice(hevc: bool, log2: u32, au: &[u8]) -> Option<Slice> {
    if hevc {
        slice_h265(log2, au)
    } else {
        slice_h264(log2, au)
    }
}

fn slice_h264(log2: u32, au: &[u8]) -> Option<Slice> {
    let at = first_nal(au)?;
    let kind = au.get(at)? & 0x1f;
    if kind != 1 && kind != 5 {
        return None;
    }
    let mut b = Bits::new(&au[at + 1..], 48);
    b.ue()?; // first_mb_in_slice
    let built = match b.ue()? {
        0 | 5 => true,
        2 | 7 => false,
        _ => return Some(Slice::Other),
    };
    if kind == 5 || !built {
        return Some(Slice::Whole);
    }
    b.ue()?; // pic_parameter_set_id
    b.u(log2 + 4)?; // frame_num
    // As chiaki-ng reads a PS5's pictures: num_ref_idx_active_override_flag, twice.
    if b.u(1)? == 1 && b.u(1)? == 1 {
        b.ue()?; // num_ref_idx_l0_active_minus1
    }
    let mut back = 0;
    if b.u(1)? == 1 {
        // ref_pic_list_modification_flag_l0: at most three changes, then the end.
        let mut ended = false;
        for _ in 0..4 {
            match b.ue()? {
                0 => back = b.ue()?, // abs_diff_pic_num_minus1
                1 | 2 => drop(b.ue()?),
                3 => {
                    ended = true;
                    break;
                }
                _ => return None,
            }
        }
        if !ended {
            return None;
        }
    }
    Some(Slice::Built(Some(back)))
}

fn slice_h265(log2: u32, au: &[u8]) -> Option<Slice> {
    let at = first_nal(au)?;
    let kind = au.get(at)? >> 1 & 0x3f;
    // A trailing picture others are built on, or one that starts the stream anew.
    if kind != 1 && !(16..=21).contains(&kind) {
        return None;
    }
    let mut b = Bits::new(au.get(at + 2..)?, 48);
    let first = b.u(1)?; // first_slice_segment_in_pic_flag
    if kind != 1 {
        b.u(1)?; // no_output_of_prior_pics_flag
    }
    b.ue()?; // slice_pic_parameter_set_id
    if first == 0 {
        b.ue()?; // slice_segment_address
    }
    let built = match b.ue()? {
        1 => true,
        2 => false,
        _ => return Some(Slice::Other),
    };
    if kind != 1 || !built {
        return Some(Slice::Whole);
    }
    b.u(log2 + 4)?; // slice_pic_order_cnt_lsb
    let mut back = None;
    if b.u(1)? == 0 {
        // short_term_ref_pic_set_sps_flag: the pictures kept are listed here, newest first.
        let negative = b.ue()?;
        if negative > 16 {
            return None;
        }
        b.ue()?; // num_positive_pics
        for i in 0..negative {
            b.ue()?; // delta_poc_s0_minus1
            if b.u(1)? == 1 {
                // used_by_curr_pic_s0_flag
                back = Some(i);
                break;
            }
        }
    }
    Some(Slice::Built(back))
}

/// Why a picture is shown or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Built on no other picture.
    Whole,
    /// Built on the picture before it, which was shown.
    Next,
    /// Built on an older picture that was shown: how a PS5 repairs the picture after a loss.
    Repair,
    /// Built on a picture that was not shown.
    Smeared,
}

impl Verdict {
    pub fn clean(self) -> bool {
        self != Verdict::Smeared
    }
}

/// The pictures of one stream that reached the decoder, by the PS5's 16-bit frame number.
#[derive(Default)]
pub struct Chain {
    hevc: bool,
    log2: Option<u32>,
    shown: VecDeque<u16>,
}

impl Chain {
    /// A stream's header: how its pictures are read from here on.
    pub fn header(&mut self, hevc: bool, data: &[u8]) {
        self.hevc = hevc;
        self.log2 = header(hevc, data);
    }

    /// Whether the header could be read; without it only whole pictures and the one after a
    /// shown one count as clean.
    pub fn reads(&self) -> bool {
        self.log2.is_some()
    }

    /// `key`: the picture starts the stream anew, as the caller reads it.
    pub fn judge(&self, au: &[u8], index: u16, key: bool) -> Verdict {
        let s = if key { Some(Slice::Whole) } else { self.log2.and_then(|l| slice(self.hevc, l, au)) };
        let back = match s {
            Some(Slice::Whole) => return Verdict::Whole,
            // Past what is remembered, the number is not one a PS5 writes: the picture before it.
            Some(Slice::Built(Some(b))) if (b as usize) < KEPT => b as u16,
            _ => 0,
        };
        match (self.shown.contains(&index.wrapping_sub(back + 1)), back) {
            (false, _) => Verdict::Smeared,
            (true, 0) => Verdict::Next,
            (true, _) => Verdict::Repair,
        }
    }

    /// The picture went to the decoder.
    pub fn show(&mut self, index: u16) {
        if self.shown.len() == KEPT {
            self.shown.pop_back();
        }
        self.shown.push_front(index);
    }

    /// The newest picture that went to the decoder.
    pub fn last(&self) -> Option<u16> {
        self.shown.front().copied()
    }

    /// What the decoder holds is not known any more: only a whole picture is clean.
    pub fn forget(&mut self) {
        self.shown.clear();
    }
}

/// Writes pictures' first bytes as a PS5 does, for the stand-in PS5 and the tests.
pub mod write {
    #[derive(Default)]
    pub struct Bits {
        d: Vec<u8>,
        n: usize,
    }

    impl Bits {
        pub fn u(&mut self, bits: u32, v: u32) -> &mut Self {
            for i in (0..bits).rev() {
                if self.n % 8 == 0 {
                    self.d.push(0);
                }
                *self.d.last_mut().unwrap() |= ((v >> i & 1) as u8) << (7 - self.n % 8);
                self.n += 1;
            }
            self
        }

        pub fn ue(&mut self, v: u32) -> &mut Self {
            let bits = 32 - (v + 1).leading_zeros();
            self.u(bits - 1, 0).u(bits, v + 1)
        }

        /// Filled up with ones, so that no byte of it is zero by chance.
        pub fn done(&mut self) -> Vec<u8> {
            while self.n % 8 != 0 {
                self.u(1, 1);
            }
            std::mem::take(&mut self.d)
        }
    }

    /// An H.264 header that says its pictures count themselves with `log2 + 4` bits.
    pub fn header_h264(log2: u32) -> Vec<u8> {
        let mut b = Bits::default();
        b.u(8, 66).u(8, 0).u(8, 30).ue(0).ue(log2);
        [&[0, 0, 0, 1, 0x67][..], &b.done()].concat()
    }

    /// An H.264 picture's first bytes: built on the picture `back` before the one before it.
    pub fn built_h264(log2: u32, frame_num: u32, back: u32) -> Vec<u8> {
        let mut b = Bits::default();
        b.ue(0).ue(0).ue(0).u(log2 + 4, frame_num).u(1, 0);
        if back == 0 {
            b.u(1, 0);
        } else {
            b.u(1, 1).ue(0).ue(back).ue(3);
        }
        [&[0, 0, 0, 1, 0x41][..], &b.done()].concat()
    }

    /// An H.265 header: the video's parameters, then the sequence's.
    pub fn header_h265(log2: u32) -> Vec<u8> {
        let mut b = Bits::default();
        b.u(4, 0).u(3, 0).u(1, 1);
        b.u(2, 0).u(1, 0).u(5, 1).u(32, 0x6000_0000).u(4, 9).u(32, 0).u(11, 0).u(1, 0).u(8, 120);
        b.ue(0).ue(1).ue(1280).ue(720).u(1, 0).ue(0).ue(0).ue(log2);
        [&[0, 0, 0, 1, 0x40, 1, 0x0c, 0xff, 0, 0, 0, 1, 0x42, 1][..], &b.done()].concat()
    }

    /// An H.265 picture's first bytes. `kept`: the pictures it lists, newest first, and for each
    /// whether it is built on it; `None`: it points at a list in the header.
    pub fn built_h265(log2: u32, count: u32, kept: Option<&[bool]>) -> Vec<u8> {
        let mut b = Bits::default();
        b.u(1, 1).ue(0).ue(1).u(log2 + 4, count);
        match kept {
            None => drop(b.u(1, 1)),
            Some(k) => {
                b.u(1, 0).ue(k.len() as u32).ue(0);
                for used in k {
                    b.ue(0).u(1, u32::from(*used));
                }
            }
        }
        [&[0, 0, 0, 1, 0x02, 1][..], &b.done()].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_back_as_written() {
        let mut w = write::Bits::default();
        for v in [0, 1, 2, 3, 6, 7, 8, 100, 65_535, 1_000_000] {
            w.ue(v);
        }
        w.u(5, 19);
        let mut b = Bits::new(&w.done(), 64);
        for v in [0, 1, 2, 3, 6, 7, 8, 100, 65_535, 1_000_000] {
            assert_eq!(b.ue(), Some(v));
        }
        assert_eq!(b.u(5), Some(19));
        // The bytes that guard against start codes are not part of the numbers.
        let mut b = Bits::new(&[0, 0, 3, 1, 0, 0, 3, 0, 0x80], 64);
        assert_eq!((b.u(24), b.u(24), b.u(8), b.u(1)), (Some(1), Some(0), Some(0x80), None));
        assert_eq!(Bits::new(&[0], 8).ue(), None);
    }

    #[test]
    fn an_h264_picture_says_what_it_is_built_on() {
        for log2 in [0, 4, 12] {
            let h = write::header_h264(log2);
            assert_eq!(header(false, &h), Some(log2), "{h:02x?}");
            for back in [0, 1, 2, 7, 15, 40] {
                let au = [write::built_h264(log2, 9, back), vec![0xab; 40]].concat();
                assert_eq!(slice(false, log2, &au), Some(Slice::Built(Some(back))), "{log2} {back} {au:02x?}");
            }
        }
        // A high profile, as a PS5 sends: more comes before the number.
        let mut b = write::Bits::default();
        b.u(8, 100).u(8, 0).u(8, 42).ue(0).ue(1).ue(0).ue(0).u(1, 0).u(1, 0).ue(5);
        assert_eq!(header(false, &[&[0, 0, 0, 1, 0x27][..], &b.done()].concat()), Some(5));
        // A whole picture, and what is no picture.
        assert_eq!(slice(false, 0, &[0, 0, 0, 1, 0x65, 0xb8, 0x40, 0xff]), Some(Slice::Whole));
        assert_eq!(slice(false, 0, &[0, 0, 0, 1, 0x67, 0x42]), None);
        assert_eq!(slice(false, 0, &[1, 2, 3]), None);
        assert_eq!(header(false, &[0, 0, 0, 1, 0x65, 0x42, 0, 30]), None);
    }

    #[test]
    fn an_h265_picture_says_what_it_is_built_on() {
        for log2 in [0, 4, 12] {
            let h = write::header_h265(log2);
            assert_eq!(header(true, &h), Some(log2), "{h:02x?}");
            let tail = vec![0xab; 40];
            let au = |kept: Option<&[bool]>| [write::built_h265(log2, 77, kept), tail.clone()].concat();
            assert_eq!(slice(true, log2, &au(None)), Some(Slice::Built(None)));
            assert_eq!(slice(true, log2, &au(Some(&[true]))), Some(Slice::Built(Some(0))));
            assert_eq!(slice(true, log2, &au(Some(&[false, false, true, true]))), Some(Slice::Built(Some(2))));
            assert_eq!(slice(true, log2, &au(Some(&[false, false]))), Some(Slice::Built(None)));
        }
        // A picture that starts the stream anew (IDR_W_RADL), an I slice in it.
        let mut b = write::Bits::default();
        b.u(1, 1).u(1, 0).ue(0).ue(2);
        assert_eq!(slice(true, 4, &[&[0, 0, 0, 1, 0x26, 1][..], &b.done(), &[0xab; 8]].concat()), Some(Slice::Whole));
        assert_eq!(header(true, &write::header_h264(0)), None);
    }

    #[test]
    fn only_pictures_built_on_shown_ones_are_clean() {
        let mut c = Chain::default();
        c.header(false, &write::header_h264(4));
        assert!(c.reads());
        let au = |back| write::built_h264(4, 0, back);
        // Nothing shown yet: only a whole picture.
        assert_eq!((c.judge(&au(0), 10, false), c.judge(&[], 10, true)), (Verdict::Smeared, Verdict::Whole));
        for i in 10..=12 {
            assert!(c.judge(&au(0), i, i == 10).clean());
            c.show(i);
        }
        // 13 is lost. 14 and 15 are built on it and on each other.
        assert_eq!(c.judge(&au(0), 14, false), Verdict::Smeared);
        assert_eq!(c.judge(&au(0), 15, false), Verdict::Smeared);
        // The PS5 heard: 16 is built on 12, three before the one before it.
        assert_eq!(c.judge(&au(2), 16, false), Verdict::Smeared);
        assert_eq!(c.judge(&au(3), 16, false), Verdict::Repair);
        c.show(16);
        assert_eq!((c.judge(&au(0), 17, false), c.last()), (Verdict::Next, Some(16)));
        // A number no PS5 writes is read as the picture before.
        assert_eq!(c.judge(&au(40), 17, false), Verdict::Next);
        // Around the end of the numbers.
        c.show(u16::MAX);
        assert_eq!(c.judge(&au(0), 0, false), Verdict::Next);
        // Only sixteen are remembered.
        for i in 100..120 {
            c.show(i);
        }
        assert_eq!((c.judge(&au(14), 120, false), c.judge(&au(15), 120, false)), (Verdict::Repair, Verdict::Repair));
        assert_eq!(c.judge(&au(1), 104, false), Verdict::Smeared);
        c.forget();
        assert_eq!(c.judge(&au(0), 120, false), Verdict::Smeared);
        // A header that cannot be read: the picture before, whatever the picture says.
        let mut c = Chain::default();
        c.header(false, &[0, 0, 0, 1, 0x67, 0x64]);
        assert!(!c.reads());
        c.show(5);
        assert_eq!((c.judge(&au(3), 6, false), c.judge(&au(3), 9, false)), (Verdict::Next, Verdict::Smeared));
    }
}
