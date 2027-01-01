use super::{Groom, HairError, Root, Settings};

/// Fixed-step animation with a bounded, optional checkpoint. Frame zero is
/// the supplied pose including its velocities. The callback receives a
/// one-based destination frame, initial settings and original roots. It must
/// produce the same controls on every call for the same frame.
pub struct Playback<F> {
    initial: Groom,
    current: Groom,
    checkpoint: Option<(u64, Groom)>,
    frame: u64,
    seconds: f32,
    drive: F,
    roots: Vec<Root>,
}

impl<F: Fn(u64, &mut Settings, &mut [Root])> Playback<F> {
    pub fn new(initial: Groom, seconds: f32, drive: F) -> Result<Self, HairError> {
        if !seconds.is_finite() || seconds <= 0. {
            return Err(HairError::Settings);
        }
        Ok(Self {
            current: initial.clone(),
            roots: initial.roots().collect(),
            initial,
            frame: 0,
            checkpoint: None,
            seconds,
            drive,
        })
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Keep this frame as the sole intermediate restart point.
    pub fn checkpoint(&mut self) {
        self.checkpoint = Some((self.frame, self.current.clone()));
    }

    /// Continue or replay whole animation steps from the nearest available
    /// earlier state. No motion is estimated from a negative time delta.
    pub fn seek(&mut self, frame: u64) -> Result<&Groom, HairError> {
        if frame < self.frame {
            self.current = self.initial.clone();
            self.frame = 0;
        }
        if let Some((at, pose)) = &self.checkpoint
            && *at <= frame
            && *at > self.frame
        {
            self.current = pose.clone();
            self.frame = *at;
        }
        while self.frame < frame {
            let mut settings = self.initial.settings;
            for (root, initial) in self.roots.iter_mut().zip(self.initial.roots()) {
                *root = initial;
            }
            (self.drive)(self.frame + 1, &mut settings, &mut self.roots);
            self.current.settings = settings;
            if let Err(error) = self.current.step_to(self.seconds, &self.roots) {
                self.current = self.initial.clone();
                self.frame = 0;
                return Err(error);
            }
            self.frame += 1;
        }
        Ok(&self.current)
    }
}
