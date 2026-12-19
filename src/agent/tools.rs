use crate::provider::Host;
use anyhow::{ensure, Context, Result};
use nova::server::NovaServer;
use rmcp::{
    model::CallToolRequestParams, service::RunningService, RoleClient, RoleServer, ServiceExt,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub(super) struct Tool {
    #[serde(skip_serializing)]
    alias: String,
    pub server_id: String,
    pub original_name: String,
    description: String,
    parameters: Value,
}

impl Tool {
    pub fn native(&self) -> bool {
        self.alias.is_empty()
    }
}

// Retain one MCP session throughout the task. AX/UIA snapshot tokens are
// session-local and must never be carried over to a fresh NovaServer.
pub(super) struct Tools {
    host: Option<Host>,
    client: RunningService<RoleClient, ()>,
    _server: RunningService<RoleServer, NovaServer>,
    local: Vec<Tool>,
}

impl Tools {
    pub async fn new(port: Option<u16>) -> Result<Self> {
        let (a, b) = tokio::io::duplex(65536);
        let (client, server) = tokio::join!(().serve(a), NovaServer::new().serve(b));
        let client = client?;
        let mut local = Vec::new();
        for tool in client.list_all_tools().await? {
            // No raw keyboard, clipboard, batch execution or global pointer control.
            if matches!(
                tool.name.as_ref(),
                "ax_read"
                    | "ax_activate"
                    | "list_windows"
                    | "list_applications"
                    | "cursor_position"
            ) {
                local.push(Tool {
                    alias: String::new(),
                    server_id: "Nova".into(),
                    original_name: tool.name.into_owned(),
                    description: tool.description.unwrap_or_default().into_owned(),
                    parameters: Value::Object((*tool.input_schema).clone()),
                });
            }
        }
        Ok(Self {
            host: port.map(Host::new).transpose()?,
            client,
            _server: server?,
            local,
        })
    }

    pub async fn discover(&self, filter: Option<&str>) -> Result<Vec<Tool>> {
        #[derive(Deserialize)]
        struct Catalog {
            tools: Vec<Tool>,
        }
        let catalog: Catalog = match &self.host {
            Some(host) => serde_json::from_value(host.tools().await?)?,
            None => Catalog { tools: Vec::new() },
        };
        let mut tools = if filter.is_none() {
            self.local.clone()
        } else {
            Vec::new()
        };
        let mut aliases = HashSet::new();
        for tool in catalog.tools {
            let tag = |s: &str| {
                s.len() == 26
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
            };
            ensure!(
                tool.alias
                    .strip_prefix("mcp__v1_")
                    .and_then(|a| a.split_once('_'))
                    .is_some_and(|(a, b)| tag(a) && tag(b))
                    && aliases.insert(tool.alias.clone()),
                "invalid or duplicated Bamboo MCP identity"
            );
            if filter.is_none_or(|server| server == tool.server_id) {
                tools.push(tool);
            }
        }
        tools.sort_by(|a, b| {
            (&a.server_id, &a.original_name).cmp(&(&b.server_id, &b.original_name))
        });
        Ok(tools)
    }

    pub async fn call(&self, tool: &Tool, args: Map<String, Value>) -> Result<String> {
        if !tool.native() {
            ensure!(
                self.discover(Some(&tool.server_id)).await?.contains(tool),
                "tool changed after planning"
            );
            return self
                .host
                .as_ref()
                .context("missing Bamboo tool host")?
                .execute(&tool.alias, &args)
                .await;
        }
        let result = self
            .client
            .call_tool(CallToolRequestParams::new(tool.original_name.clone()).with_arguments(args))
            .await?;
        let text = result
            .content
            .first()
            .and_then(|c| c.as_text())
            .context("missing Nova text result")?;
        ensure!(
            result.is_error != Some(true),
            "Nova tool failed: {:?}",
            text.text
        );
        Ok(text.text.clone())
    }
}
