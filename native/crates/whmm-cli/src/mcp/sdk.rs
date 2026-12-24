//! The only place that uses the MCP SDK: it takes each accepted tool call, starts it and hands the answer back to
//! [`Session`], which writes the line. The SDK's own result types are not written: they keep no key order.
use std::sync::Arc;

use rmcp::model::{
    ClientNotification, ClientRequest, EmptyResult, RequestId, ServerConfig, ServerResult,
};
use rmcp::service::{NotificationContext, RequestContext, RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use rmcp::{ErrorData, RoleServer, Service};
use tokio::sync::mpsc::UnboundedReceiver;

use super::session::{Call, Session};

struct Calls(Arc<Session>);

impl Service<RoleServer> for Calls {
    async fn handle_request(
        &self,
        _request: ClientRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<ServerResult, ErrorData> {
        if let RequestId::Number(id) = context.id {
            self.0.finish(id).await;
        }
        Ok(ServerResult::EmptyResult(EmptyResult {}))
    }

    async fn handle_notification(
        &self,
        _notification: ClientNotification,
        _context: NotificationContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        Ok(())
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::default()
    }
}

struct Lines {
    incoming: UnboundedReceiver<Call>,
    session: Arc<Session>,
}

impl Transport<RoleServer> for Lines {
    type Error = std::io::Error;

    fn send(
        &mut self,
        message: TxJsonRpcMessage<RoleServer>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        let id = match &message {
            rmcp::model::JsonRpcMessage::Response(response) => Some(&response.id),
            rmcp::model::JsonRpcMessage::Error(error) => error.id.as_ref(),
            _ => None,
        };
        if let Some(RequestId::Number(id)) = id {
            self.session.answer(*id);
        }
        std::future::ready(Ok(()))
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        loop {
            let call = self.incoming.recv().await?;
            let message = serde_json::json!({
                "jsonrpc": "2.0",
                "id": call.id,
                "method": "tools/call",
                "params": { "name": call.name },
            });
            match serde_json::from_value(message) {
                Ok(message) => return Some(message),
                // Not reached: the message is one the SDK defines.
                Err(_) => self.session.answer(call.id),
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Runs until the input ends and every call has its answer.
pub async fn serve(incoming: UnboundedReceiver<Call>, session: Arc<Session>) {
    let transport = Lines {
        incoming,
        session: session.clone(),
    };
    let running = rmcp::service::serve_directly(Calls(session), transport, None);
    let _ = running.waiting().await;
}
