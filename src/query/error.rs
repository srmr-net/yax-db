//! XPath/XQuery static and dynamic error codes and structured diagnostics.
use super::{Arc, CastError, QName};

/// reserved for implementation gaps and is never a standard error match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    XTDE3340,
    XTDE3350,
    XTTE3360,
    XTSE3470,
    XTSE3500,
    XTDE3480,
    XTDE3490,
    XTDE3510,
    XTDE1260,
    XTDE1270,
    XTDE1370,
    XTDE1380,
    XTDE1390,
    XTDE1400,
    XTDE1440,
    XTTE1555,
    XTDE1360,
    XTDE1061,
    XTDE1071,
    XUST0001,
    XUST0002,
    XUST0003,
    XUST0026,
    XUST0028,
    XUST0032,
    XUST0033,
    XUST0034,
    XUDY0038,
    XUTY0004,
    XUTY0022,
    XUTY0005,
    XUTY0006,
    XUTY0007,
    XUTY0008,
    XUTY0010,
    XUTY0011,
    XUTY0012,
    XUTY0013,
    XUDY0014,
    XUDY0021,
    XUDY0023,
    XUDY0024,
    XUDY0009,
    XUDY0015,
    XUDY0016,
    XUDY0017,
    XUDY0027,
    XUDY0029,
    XUDY0030,
    XUDY0031,
    XUDY0037,
    FOUP0001,
    FOUP0002,
    XPST0001,
    XQST0046,
    XQST0134,
    XQST0070,
    XQDY0054,
    XQST0047,
    XQST0048,
    XQST0059,
    XQST0088,
    XQST0106,
    XQST0116,
    XQST0034,
    XQST0045,
    XQST0060,
    XQST0031,
    XQST0057,
    XQST0058,
    XQST0104,
    XQDY0084,
    XQDY0027,
    XQDY0061,
    XQTY0030,
    XQST0009,
    XQST0075,
    XQST0087,
    XQST0123,
    XQST0032,
    XQST0033,
    XQST0049,
    XQST0055,
    XQST0066,
    XQST0040,
    XQST0071,
    XQST0022,
    XQST0085,
    XQST0089,
    XQST0094,
    XQST0097,
    XQST0098,
    XQST0111,
    XQST0114,
    XQST0103,
    XQST0108,
    XQST0109,
    XQST0119,
    XQST0110,
    SEPM0004,
    SESU0007,
    SERE0014,
    SERE0015,
    SERE0008,
    XQST0090,
    XQST0118,
    XQDY0025,
    XQDY0026,
    XQDY0041,
    XQDY0044,
    XQDY0064,
    XQDY0072,
    XQDY0074,
    XQDY0096,
    XQDY0101,
    XQDY0102,
    XQTY0024,
    XQTY0086,
    XQTY0105,
    XQST0039,
    XQST0038,
    XQST0068,
    XQST0065,
    XQST0067,
    XQST0079,
    XQST0099,
    XQST0113,
    XQST0125,
    XQST0069,
    XQST0076,
    XQST0052,
    XPST0051,
    XPST0080,
    XTSE1060,
    XTSE1070,
    XPST0003,
    XPST0008,
    XPST0017,
    XPST0081,
    XPDY0002,
    XPDY0050,
    XPTY0004,
    XPTY0018,
    XPTY0019,
    XPTY0020,
    XPTY0117,
    FOAR0001,
    FOAR0002,
    FOCA0001,
    FOCA0002,
    FODT0001,
    FODT0002,
    FOCA0003,
    FOCA0005,
    FOER0000,
    FOCH0003,
    FOCH0004,
    FODT0003,
    FORG0008,
    FORG0002,
    FORG0010,
    FONS0005,
    FODC0001,
    FODC0002,
    FODC0004,
    FODC0005,
    SEPM0016,
    SEPM0017,
    SEPM0018,
    SEPM0019,
    SEPM0009,
    SEPM0010,
    SESU0011,
    SESU0013,
    FODC0006,
    FOUT1170,
    FOUT1190,
    FOUT1200,
    FODF1280,
    FODF1310,
    FOFD1340,
    FOFD1350,
    FOJS0001,
    FOJS0003,
    FOJS0005,
    FOJS0006,
    FOJS0007,
    XQDY0137,
    FOAY0001,
    FOAY0002,
    FOAP0001,
    FOQM0001,
    FOQM0002,
    FOQM0005,
    FOXT0002,
    FOXT0003,
    SERE0020,
    SERE0022,
    SERE0023,
    SENR0001,
    FOTY0012,
    FOTY0013,
    FOTY0014,
    FOTY0015,
    FORG0001,
    FORG0003,
    FORG0004,
    FORG0005,
    FORG0006,
    FOCH0001,
    FOCH0002,
    FORX0001,
    FORX0002,
    FORX0003,
    FORX0004,
    FONS0004,
    Unsupported,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorPhase {
    Static,
    Dynamic,
}
impl ErrorCode {
    fn phase(self) -> ErrorPhase {
        match self {
            Self::XUST0001
            | Self::XUST0002
            | Self::XUST0003
            | Self::XUST0026
            | Self::XUST0028
            | Self::XUST0032
            | Self::XUST0033
            | Self::XUST0034
            | Self::XPST0001
            | Self::XQST0046
            | Self::XQST0134
            | Self::XQST0047
            | Self::XQST0048
            | Self::XQST0059
            | Self::XQST0088
            | Self::XQST0106
            | Self::XQST0116
            | Self::XQST0045
            | Self::XQST0060
            | Self::XQST0031
            | Self::XQST0057
            | Self::XQST0058
            | Self::XQST0104
            | Self::XQST0009
            | Self::XQST0075
            | Self::XQST0087
            | Self::XQST0123
            | Self::XQST0032
            | Self::XQST0033
            | Self::XQST0049
            | Self::XQST0055
            | Self::XQST0066
            | Self::XQST0040
            | Self::XQST0071
            | Self::XQST0022
            | Self::XQST0085
            | Self::XQST0097
            | Self::XQST0098
            | Self::XQST0111
            | Self::XQST0114
            | Self::XQST0089
            | Self::XQST0094
            | Self::XQST0108
            | Self::XQST0109
            | Self::XQST0119
            | Self::XQST0110
            | Self::XQST0103
            | Self::XQST0090
            | Self::XQST0118
            | Self::XQST0070
            | Self::XQST0039
            | Self::XQST0069
            | Self::XQST0076
            | Self::XQST0038
            | Self::XQST0068
            | Self::XQST0065
            | Self::XQST0067
            | Self::XQST0079
            | Self::XQST0099
            | Self::XQST0113
            | Self::XQST0125
            | Self::XQST0052
            | Self::XPST0051
            | Self::XPST0080
            | Self::XTSE1060
            | Self::XTSE1070
            | Self::XPST0003
            | Self::XPST0008
            | Self::XPST0017
            | Self::XPST0081 => ErrorPhase::Static,
            _ => ErrorPhase::Dynamic,
        }
    }
}
impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl From<CastError> for ErrorCode {
    fn from(code: CastError) -> Self {
        match code {
            CastError::FOAR0001 => Self::FOAR0001,
            CastError::FOAR0002 => Self::FOAR0002,
            CastError::FOCA0001 => Self::FOCA0001,
            CastError::FOCA0002 => Self::FOCA0002,
            CastError::FOCA0005 => Self::FOCA0005,
            CastError::FODT0001 => Self::FODT0001,
            CastError::FODT0002 => Self::FODT0002,
            CastError::FODT0003 => Self::FODT0003,
            CastError::FONS0004 => Self::FONS0004,
            CastError::FORG0001 => Self::FORG0001,
            CastError::FORG0006 => Self::FORG0006,
            CastError::FORG0008 => Self::FORG0008,
            CastError::FORG0010 => Self::FORG0010,
            CastError::XPTY0004 => Self::XPTY0004,
        }
    }
}
#[derive(Debug, Clone, thiserror::Error)]
#[error("{} at {line}:{column}: {message}", self.code_name())]
pub struct Error {
    pub error_name: Option<QName>,
    pub(crate) payload: Option<Arc<()>>,
    pub(crate) stylesheet_failure: Option<Box<crate::xslt::Failure>>,
    pub(super) binding_epoch: u64,
    pub code: ErrorCode,
    pub phase: ErrorPhase,
    pub line: usize,
    pub column: usize,
    pub offset: usize,
    pub message: String,
}
impl Error {
    /// The exact error QName supplied to fn:error, or the standard local code.
    pub fn code_name(&self) -> String {
        match &self.error_name {
            None => self.code.to_string(),
            Some(q) if q.uri == "http://www.w3.org/2005/xqt-errors" => q.local.clone(),
            Some(q) => format!("Q{{{}}}{}", q.uri, q.local),
        }
    }

    pub(super) fn stylesheet(source: &str, offset: usize, e: crate::xslt::Error) -> Self {
        if e.code == "UNSUPPORTED" {
            return Self::new(source, offset, ErrorCode::Unsupported, &e.message);
        }
        let mut err = Self::new(source, offset, ErrorCode::FOER0000, &e.message);
        err.error_name = Some(crate::xslt::expanded_error(&e.code));
        err.payload = e.failure.payload.clone();
        err.stylesheet_failure = Some(Box::new(e.failure));
        err
    }

    pub(super) fn at(source: &str, offset: usize, message: &str) -> Self {
        Self {
            phase: ErrorPhase::Static,
            ..Self::new(source, offset, ErrorCode::Unsupported, message)
        }
    }
    pub(super) fn new(source: &str, offset: usize, code: ErrorCode, message: &str) -> Self {
        let prefix = &source[..offset];
        Self {
            code,
            error_name: None,
            payload: None,
            stylesheet_failure: None,
            binding_epoch: u64::MAX,
            phase: code.phase(),
            offset,
            line: prefix.bytes().filter(|&b| b == b'\n').count() + 1,
            column: prefix
                .rsplit('\n')
                .next()
                .map_or(0, |line| line.chars().count())
                + 1,
            message: message.into(),
        }
    }
}
