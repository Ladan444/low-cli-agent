//! Состояние режимов, прав и учёта токенов. Интеграция с CLI и API выполняется отдельно.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Plan, Act, Auto }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effort { Low, Med, High }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission { Auto, Ask, Deny }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Read, Write, Exec, Mcp }

#[derive(Clone, Copy, Debug)]
pub struct Permissions {
    pub read: Permission,
    pub write: Permission,
    pub exec: Permission,
    pub mcp: Permission,
}

impl Permissions {
    pub fn new(safe: bool) -> Self {
        Self {
            read: Permission::Auto,
            write: if safe { Permission::Ask } else { Permission::Auto },
            exec: Permission::Ask,
            mcp: Permission::Ask,
        }
    }

    pub fn set(&mut self, group: Group, value: Permission) -> Result<(), &'static str> {
        if group == Group::Exec && value == Permission::Auto {
            return Err("Выполнение команд всегда требует подтверждения");
        }
        match group {
            Group::Read => self.read = value,
            Group::Write => self.write = value,
            Group::Exec => self.exec = value,
            Group::Mcp => self.mcp = value,
        }
        Ok(())
    }

    /// PLAN и явный запрет имеют приоритет перед автоматическим режимом.
    pub fn effective(&self, mode: Mode, group: Group) -> Permission {
        if mode == Mode::Plan && group != Group::Read { return Permission::Deny; }
        let configured = match group {
            Group::Read => self.read,
            Group::Write => self.write,
            Group::Exec => self.exec,
            Group::Mcp => self.mcp,
        };
        if configured == Permission::Deny { return Permission::Deny; }
        if group == Group::Exec { return Permission::Ask; }
        if mode == Mode::Auto && matches!(group, Group::Read | Group::Write) {
            return Permission::Auto;
        }
        configured
    }
}

#[derive(Debug, Default)]
pub struct Usage {
    pub session_in: u64,
    pub session_out: u64,
    /// Оценка занятого контекста по последнему ответу, а не точный размер следующего запроса.
    pub current_context: Option<u64>,
}
impl Usage {
    pub fn record(&mut self, input: Option<u64>, output: Option<u64>, total: Option<u64>) {
        if let Some(n) = input { self.session_in = self.session_in.saturating_add(n); }
        if let Some(n) = output { self.session_out = self.session_out.saturating_add(n); }
        self.current_context = total.or_else(|| input.zip(output).map(|(a, b)| a.saturating_add(b)));
    }
    pub fn clear_context(&mut self) { self.current_context = Some(0); }
    pub fn mark_unknown(&mut self) { self.current_context = None; }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plan_blocks_everything_except_read() {
        let p = Permissions::new(false);
        assert_eq!(p.effective(Mode::Plan, Group::Read), Permission::Auto);
        for group in [Group::Write, Group::Exec, Group::Mcp] {
            assert_eq!(p.effective(Mode::Plan, group), Permission::Deny);
        }
    }
    #[test]
    fn shell_never_auto_and_deny_wins() {
        let mut p = Permissions::new(true);
        assert!(p.set(Group::Exec, Permission::Auto).is_err());
        assert_eq!(p.effective(Mode::Auto, Group::Exec), Permission::Ask);
        p.set(Group::Write, Permission::Deny).unwrap();
        assert_eq!(p.effective(Mode::Auto, Group::Write), Permission::Deny);
    }
    #[test]
    fn usage_does_not_claim_unknown_is_zero() {
        let mut u = Usage::default();
        u.record(Some(12), Some(3), None);
        assert_eq!(u.current_context, Some(15));
        u.record(None, None, None);
        assert_eq!(u.current_context, None);
        assert_eq!((u.session_in, u.session_out), (12, 3));
        u.clear_context();
        assert_eq!(u.current_context, Some(0));
        assert_eq!((u.session_in, u.session_out), (12, 3));
    }
}
