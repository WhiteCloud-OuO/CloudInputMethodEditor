//! MCP 工具参数、结果与查询转换。

mod backup_export_request;
mod backup_import_request;
mod candidate_view;
mod config_get_request;
mod config_set_request;
mod double_pinyin_request;
mod lookup_request;
mod lookup_response;
mod phrase_request;
mod query;
mod segment_request;
mod segment_response;
mod segmentation_view;
mod shape_code_request;
mod syllable_view;
mod translate_dictionary_request;
mod translate_sense;
mod word_bank_request;

pub use backup_export_request::BackupExportRequest;
pub use backup_import_request::BackupImportRequest;
pub use candidate_view::CandidateView;
pub use config_get_request::ConfigGetRequest;
pub use config_set_request::ConfigSetRequest;
pub use double_pinyin_request::DoublePinyinRequest;
pub use lookup_request::LookupRequest;
pub use lookup_response::LookupResponse;
pub use phrase_request::PhraseRequest;
pub use query::{build_lookup_response, build_segment_response, query};
pub use segment_request::SegmentRequest;
pub use segment_response::SegmentResponse;
pub use segmentation_view::SegmentationView;
pub use shape_code_request::ShapeCodeRequest;
pub use syllable_view::SyllableView;
pub use translate_dictionary_request::TranslateDictionaryRequest;
pub use translate_sense::TranslateSense;
pub use word_bank_request::WordBankRequest;
