//! rmcp 的 ServerHandler：查询工具与配置 / 数据管理工具，文件与引擎操作放到 blocking 线程。

use std::sync::{Arc, Mutex};

use cloudime_core::Engine;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{Json, ServerHandler, tool, tool_handler, tool_router};
use serde_json::Value;

use crate::data::{DictionaryInfoResponse, LoadOptions};
use crate::tools::{
    BackupExportRequest, BackupImportRequest, ConfigGetRequest, ConfigSetRequest,
    DoublePinyinRequest, LookupRequest, LookupResponse, PhraseRequest, SegmentRequest,
    SegmentResponse, ShapeCodeRequest, TranslateDictionaryRequest, WordBankRequest,
};
use crate::workspace::Workspace;

/// 云朵 MCP Server。
#[derive(Clone)]
pub struct CloudimeServer {
    engine: Arc<Mutex<Engine>>,
    info: Arc<Mutex<DictionaryInfoResponse>>,
    workspace: Arc<Workspace>,
    load_options: LoadOptions,
    tool_router: ToolRouter<Self>,
}

impl CloudimeServer {
    /// 用已装载的 Engine、词库信息与目录上下文建服务。
    pub fn new(
        engine: Engine,
        info: DictionaryInfoResponse,
        workspace: Workspace,
        load_options: LoadOptions,
    ) -> Self {
        Self {
            engine: Arc::new(Mutex::new(engine)),
            info: Arc::new(Mutex::new(info)),
            workspace: Arc::new(workspace),
            load_options,
            tool_router: Self::tool_router(),
        }
    }

    async fn run_admin<F>(&self, task: F) -> Result<Json<Value>, String>
    where
        F: FnOnce(&Workspace) -> Result<(Value, bool), String> + Send + 'static,
    {
        let workspace = Arc::clone(&self.workspace);
        let (value, reload) = tokio::task::spawn_blocking(move || task(&workspace))
            .await
            .map_err(|error| format!("后台线程退出：{error}"))??;
        if reload {
            self.reload_data().await?;
        }
        Ok(Json(value))
    }

    async fn reload_data(&self) -> Result<(), String> {
        let options = self.load_options.clone();
        let engine = Arc::clone(&self.engine);
        let info = Arc::clone(&self.info);
        tokio::task::spawn_blocking(move || {
            let loaded =
                crate::data::load(&options).map_err(|error| format!("重载词库失败：{error}"))?;
            let mut guard = engine.lock().map_err(|_| "查询线程状态锁失败".to_owned())?;
            *guard = loaded.engine;
            if let Ok(mut info) = info.lock() {
                *info = loaded.info;
            }
            Ok::<_, String>(())
        })
        .await
        .map_err(|error| format!("后台线程退出：{error}"))?
    }
}

#[tool_router(router = tool_router)]
impl CloudimeServer {
    /// 返回拼音的所有切分方式和首选切分。
    #[tool(
        name = "cloudime_segment_pinyin",
        description = "切分拼音串，返回所有合法切分、首选切分和末尾未完成部分"
    )]
    pub async fn segment_pinyin(
        &self,
        parameters: Parameters<SegmentRequest>,
    ) -> Result<Json<SegmentResponse>, String> {
        let request = parameters.0;
        let input = request.pinyin;
        let response_input = input.clone();
        let use_jian_pin = request.use_jian_pin;
        let engine = Arc::clone(&self.engine);
        let query = tokio::task::spawn_blocking(move || {
            let mut engine = engine.lock().map_err(|_| "查询线程状态锁失败".to_owned())?;
            crate::tools::query(&mut engine, &input, use_jian_pin)
        })
        .await
        .map_err(|error| format!("查询线程退出：{error}"))??;
        Ok(Json(crate::tools::build_segment_response(
            &response_input,
            &query,
        )))
    }

    /// 按拼音查询候选。
    #[tool(
        name = "cloudime_lookup_pinyin",
        description = "按拼音查询云朵词库，返回排序后的候选、切分和权重"
    )]
    pub async fn lookup_pinyin(
        &self,
        parameters: Parameters<LookupRequest>,
    ) -> Result<Json<LookupResponse>, String> {
        let request = parameters.0;
        let input = request.pinyin;
        let response_input = input.clone();
        let limit = request.limit;
        let use_jian_pin = request.use_jian_pin;
        let engine = Arc::clone(&self.engine);
        let query = tokio::task::spawn_blocking(move || {
            let mut engine = engine.lock().map_err(|_| "查询线程状态锁失败".to_owned())?;
            crate::tools::query(&mut engine, &input, use_jian_pin)
        })
        .await
        .map_err(|error| format!("查询线程退出：{error}"))??;
        Ok(Json(crate::tools::build_lookup_response(
            &response_input,
            &query,
            limit,
        )))
    }

    /// 列出当前加载的词库信息。
    #[tool(
        name = "cloudime_dictionary_info",
        description = "列出主词库与已加载第三方词库的名称、条数和许可证"
    )]
    pub async fn dictionary_info(&self) -> Json<DictionaryInfoResponse> {
        Json(
            self.info
                .lock()
                .map(|info| info.clone())
                .unwrap_or(DictionaryInfoResponse {
                    dictionaries: Vec::new(),
                    rare_enabled: false,
                }),
        )
    }

    /// 读配置。
    #[tool(
        name = "cloudime_config_get",
        description = "读取输入法当前配置（整份、某一节或某一项）；配置路径在 %APPDATA%\\CloudIME\\config.toml"
    )]
    pub async fn config_get(
        &self,
        parameters: Parameters<ConfigGetRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| {
            crate::admin::config::get(workspace, request).map(|value| (value, false))
        })
        .await
    }

    /// 改配置。
    #[tool(
        name = "cloudime_config_set",
        description = "修改一个输入法配置项（保留注释与其它内容）；写入前校验配置节、键名与取值，输入法服务会热加载"
    )]
    pub async fn config_set(
        &self,
        parameters: Parameters<ConfigSetRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| {
            crate::admin::config::set(workspace, request).map(|value| (value, false))
        })
        .await
    }

    /// 词库与用户自造词管理。
    #[tool(
        name = "cloudime_word_bank",
        description = "管理词库：action=list/import/remove 管理第三方词库；list_user_words/save_user_word/remove_user_word 管理用户自造词"
    )]
    pub async fn word_bank(
        &self,
        parameters: Parameters<WordBankRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::word_bank::execute(workspace, request))
            .await
    }

    /// 用户短语管理。
    #[tool(
        name = "cloudime_phrase",
        description = "管理用户短语：action=list/save/remove/import/export；支持新增、编辑、删除、导入合并与导出 .db"
    )]
    pub async fn phrase(
        &self,
        parameters: Parameters<PhraseRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::phrase::execute(workspace, request))
            .await
    }

    /// 翻译词典管理。
    #[tool(
        name = "cloudime_translate_dictionary",
        description = "管理本地翻译词典：action=list/select/import/create/remove，list_entries/save_entry/remove_entry 增删改 .db 词条"
    )]
    pub async fn translate_dictionary(
        &self,
        parameters: Parameters<TranslateDictionaryRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::translate::execute(workspace, request))
            .await
    }

    /// 形码方案与码表管理。
    #[tool(
        name = "cloudime_shape_code",
        description = "管理形码方案与码表：action=list_schemes/select_scheme/list_banks/import_bank/remove_bank/list_entries/save_entry/remove_entry"
    )]
    pub async fn shape_code(
        &self,
        parameters: Parameters<ShapeCodeRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::shape_code::execute(workspace, request))
            .await
    }

    /// 双键拼音方案与辅助码管理。
    #[tool(
        name = "cloudime_double_pinyin",
        description = "管理双键拼音方案与辅助码表：action=list_schemes/get_scheme/save_scheme/delete_scheme/select_scheme、辅助码选择与条目增删改、set_auxiliary_mode/set_mixture_input/set_candidate_auxiliary/apply"
    )]
    pub async fn double_pinyin(
        &self,
        parameters: Parameters<DoublePinyinRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::double_pinyin::execute(workspace, request))
            .await
    }

    /// 导出配置备份。
    #[tool(
        name = "cloudime_backup_export",
        description = "导出设置页同款配置备份 zip（用户自造词、短语、脚本、第三方词库、设置、主题与本地词典）"
    )]
    pub async fn backup_export(
        &self,
        parameters: Parameters<BackupExportRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::backup::export(workspace, request))
            .await
    }

    /// 导入并应用配置备份。
    #[tool(
        name = "cloudime_backup_import",
        description = "导入设置页导出的配置备份 zip 并应用：覆盖用户数据、刷新本进程词库，默认重启输入法服务"
    )]
    pub async fn backup_import(
        &self,
        parameters: Parameters<BackupImportRequest>,
    ) -> Result<Json<Value>, String> {
        let request = parameters.0;
        self.run_admin(move |workspace| crate::admin::backup::import(workspace, request))
            .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CloudimeServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("cloudime", env!("CARGO_PKG_VERSION"));
        info.instructions = Some(
            "查询云朵输入法的词库与拼音，并管理配置、词库、短语、翻译词典、形码与双键拼音方案以及配置备份。"
                .to_owned(),
        );
        info
    }
}
