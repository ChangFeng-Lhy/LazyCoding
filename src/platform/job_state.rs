#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Created,
    ReadyWithJob,
    ReadyDegraded,
    AccountingVerified,
    Resumed,
    DegradedResumed,
    Terminating,
    Empty,
    Residual(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLifecycle {
    state: JobState,
}

impl Default for JobLifecycle {
    fn default() -> Self {
        Self {
            state: JobState::Created,
        }
    }
}

impl JobLifecycle {
    #[cfg(test)]
    pub fn state(&self) -> JobState {
        self.state
    }

    pub fn host_ready(&mut self, assigned: bool) -> Result<(), &'static str> {
        if self.state != JobState::Created {
            return Err("host ready is valid only after Job creation");
        }
        self.state = if assigned {
            JobState::ReadyWithJob
        } else {
            JobState::ReadyDegraded
        };
        Ok(())
    }

    pub fn verify_accounting(&mut self, active_processes: u32) -> Result<(), &'static str> {
        if self.state != JobState::ReadyWithJob {
            return Err("Job accounting requires an assigned, ready shell");
        }
        if active_processes == 0 {
            return Err("Job accounting was empty before shell resume");
        }
        self.state = JobState::AccountingVerified;
        Ok(())
    }

    pub fn resume_sent(&mut self) -> Result<(), &'static str> {
        self.state = match self.state {
            JobState::AccountingVerified => JobState::Resumed,
            JobState::ReadyDegraded => JobState::DegradedResumed,
            _ => return Err("shell resume requires ready and verified Job accounting"),
        };
        Ok(())
    }

    pub fn begin_cleanup(&mut self) {
        if !matches!(self.state, JobState::Empty | JobState::Residual(_)) {
            self.state = JobState::Terminating;
        }
    }

    pub fn finish_cleanup(&mut self, residual: u32) -> Result<(), &'static str> {
        if self.state != JobState::Terminating {
            return Err("Job cleanup completion requires termination to begin");
        }
        self.state = if residual == 0 {
            JobState::Empty
        } else {
            JobState::Residual(residual)
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_is_resumed_only_after_job_accounting_verifies_assignment() {
        let mut lifecycle = JobLifecycle::default();
        assert!(lifecycle.resume_sent().is_err());
        lifecycle.host_ready(true).unwrap();
        assert!(lifecycle.verify_accounting(0).is_err());
        assert!(lifecycle.resume_sent().is_err());
        lifecycle.verify_accounting(1).unwrap();
        lifecycle.resume_sent().unwrap();
        assert_eq!(lifecycle.state(), JobState::Resumed);
        lifecycle.begin_cleanup();
        lifecycle.finish_cleanup(0).unwrap();
        assert_eq!(lifecycle.state(), JobState::Empty);
    }

    #[test]
    fn unavailable_job_uses_an_explicit_degraded_state_and_keeps_residuals_visible() {
        let mut lifecycle = JobLifecycle::default();
        lifecycle.host_ready(false).unwrap();
        lifecycle.resume_sent().unwrap();
        assert_eq!(lifecycle.state(), JobState::DegradedResumed);
        lifecycle.begin_cleanup();
        lifecycle.finish_cleanup(2).unwrap();
        assert_eq!(lifecycle.state(), JobState::Residual(2));
    }

    #[test]
    fn duplicate_or_reordered_host_messages_are_rejected() {
        let mut lifecycle = JobLifecycle::default();
        lifecycle.host_ready(true).unwrap();
        assert!(lifecycle.host_ready(true).is_err());
        lifecycle.verify_accounting(1).unwrap();
        lifecycle.resume_sent().unwrap();
        assert!(lifecycle.resume_sent().is_err());
    }
}
