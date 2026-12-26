//! まとまりごとに復号した音声を、求められた長さずつ渡す。

/// 復号したまとまりを持つ音声の読み手。
pub trait Buffered {
    fn channel_count(&self) -> usize;

    /// 復号したまとまりと、その読んだ位置。
    fn buffer(&mut self) -> (&[f32], &mut usize);

    /// 次のまとまりを復号する。終わりなら `false`。
    fn fill(&mut self) -> bool;

    /// `frames` までを `output` に足し、足した長さを返す。
    fn read_buffered(&mut self, output: &mut Vec<f32>, frames: usize) -> usize {
        let channels = self.channel_count();
        let wanted = frames * channels;
        let mut count = 0;
        while count < wanted {
            let (samples, used) = self.buffer();
            if *used < samples.len() {
                let end = samples.len().min(*used + wanted - count);
                output.extend_from_slice(&samples[*used..end]);
                count += end - *used;
                *used = end;
            } else if !self.fill() {
                break;
            }
        }
        count / channels
    }
}
