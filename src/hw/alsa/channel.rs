use super::*;

pub struct AlsaChannel<'a> {
    pub(super) driver: &'a mut HwDriver,
}

impl<'a> AlsaChannel<'a> {
    pub fn run_cycle(&mut self) -> std::io::Result<()> {
        self.driver.run_cycle().map_err(std::io::Error::other)
    }

    pub fn run_assist_step(&mut self) -> std::io::Result<bool> {
        Ok(false)
    }
}
