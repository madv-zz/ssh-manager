//! The text clipboard channel. Text only: no files are offered or accepted.

use ironrdp::cliprdr::backend::CliprdrBackend;
use ironrdp::cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use zeroize::Zeroizing;

use crate::MAX_CLIPBOARD;

/// What the channel asks of the session, handled after each server message.
pub(crate) enum Pending {
    /// Tell the server which formats we have.
    Advertise,
    /// The server wants our text.
    Send(ClipboardFormatId),
    Offered,
    Text(Zeroizing<String>),
}

#[derive(Default)]
pub(crate) struct Backend {
    /// The local text the server may ask for.
    pub(crate) text: Option<Zeroizing<String>>,
    pub(crate) pending: Vec<Pending>,
    /// The server has text for us.
    pub(crate) available: bool,
}

/// Never the content.
impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Backend")
    }
}

/// More than this waiting means a server that floods; the rest is dropped.
const MAX_PENDING: usize = 16;

impl Backend {
    fn push(&mut self, pending: Pending) {
        if self.pending.len() < MAX_PENDING {
            self.pending.push(pending);
        }
    }

    pub(crate) fn formats(&self) -> Vec<ClipboardFormat> {
        match self.text {
            Some(_) => vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)],
            None => Vec::new(),
        }
    }

    /// The answer to a request for `format`.
    pub(crate) fn data(&self, format: ClipboardFormatId) -> FormatDataResponse<'static> {
        match &self.text {
            Some(text) if format == ClipboardFormatId::CF_UNICODETEXT => {
                FormatDataResponse::new_unicode_string(text)
            }
            _ => FormatDataResponse::new_error(),
        }
    }
}

impl ironrdp::core::AsAny for Backend {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        // UTF-16, the terminator and the header.
        Some(2 * MAX_CLIPBOARD + 64)
    }

    fn temporary_directory(&self) -> &str {
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {
        // Text set while the channel was starting was not in the first list.
        if self.text.is_some() {
            self.push(Pending::Advertise);
        }
    }

    fn on_request_format_list(&mut self) {
        self.push(Pending::Advertise);
    }

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        self.available = available_formats
            .iter()
            .any(|format| format.id() == ClipboardFormatId::CF_UNICODETEXT);
        if self.available {
            self.push(Pending::Offered);
        }
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.push(Pending::Send(request.format));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if response.is_error() || response.data().len() > 2 * MAX_CLIPBOARD + 2 {
            return;
        }
        if let Ok(text) = response.to_unicode_string() {
            let text = Zeroizing::new(text);
            if text.len() <= MAX_CLIPBOARD {
                self.push(Pending::Text(text));
            }
        }
    }

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _: LockDataId) {}

    fn on_unlock(&mut self, _: LockDataId) {}
}
