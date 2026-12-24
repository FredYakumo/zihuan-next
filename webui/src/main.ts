import { createApp } from "vue";
import { createRouter, createWebHistory } from "vue-router";
import TDesignVueNext from "tdesign-vue-next";
import "tdesign-vue-next/dist/tdesign.css";

import { bootstrapGraphEditor } from "./graph_editor_bootstrap";
import AdminApp from "./admin/AdminApp.vue";
import Dashboard from "./admin/dashboard/Dashboard.vue";
import Connections from "./admin/connections/Connections.vue";
import ConnectionEdit from "./admin/connections/ConnectionEdit.vue";
import ConnectionManager from "./admin/connection-manager/ConnectionManager.vue";
import Llm from "./admin/llm/Llm.vue";
import LlmEdit from "./admin/llm/LlmEdit.vue";
import AgentConfig from "./admin/agents/AgentConfig.vue";
import AgentConfigEdit from "./admin/agents/AgentConfigEdit.vue";
import Planers from "./admin/agents/Planers.vue";
import PlanerEdit from "./admin/agents/PlanerEdit.vue";
import RoleService from "./admin/agents/RoleService.vue";
import ServiceEdit from "./admin/agents/ServiceEdit.vue";
import Graphs from "./admin/graphs/Graphs.vue";
import Tasks from "./admin/tasks/Tasks.vue";
import ScheduledTasks from "./admin/scheduled-tasks/ScheduledTasks.vue";
import Logs from "./admin/logs/Logs.vue";
import Commands from "./admin/commands/Commands.vue";
import Permissions from "./admin/permissions/Permissions.vue";
import Chat from "./admin/chat/Chat.vue";
import DataExplorer from "./admin/data-explorer/DataExplorer.vue";
import MessagesExplorer from "./admin/data-explorer/messages/MessagesExplorer.vue";
import MemoriesExplorer from "./admin/data-explorer/memories/MemoriesExplorer.vue";
import ImagesExplorer from "./admin/data-explorer/images/ImagesExplorer.vue";
import ContextsExplorer from "./admin/data-explorer/contexts/ContextsExplorer.vue";
import ModelStatistics from "./admin/data-explorer/ModelStatistics.vue";
import DataExplorerDetail from "./admin/data-explorer/DataExplorerDetail.vue";
import ModelUsageDetail from "./admin/data-explorer/ModelUsageDetail.vue";
import Settings from "./admin/settings/Settings.vue";
import ApiKeys from "./admin/settings/ApiKeys.vue";
import Plugins from "./admin/plugins/Plugins.vue";
import ModelWeights from "./admin/model-weights/ModelWeights.vue";
import "./admin/admin.scss";
import "./ui/theme.css";
import { initTheme, loadThemes } from "./ui/theme";
import { ws } from "./api/ws";
import { initLogStream } from "./admin/logs/logStream";

async function main() {
  if (window.location.pathname.startsWith("/editor")) {
    await bootstrapGraphEditor();
    return;
  }

  initTheme();
  await loadThemes();
  ws.connect();
  initLogStream();

  const router = createRouter({
    history: createWebHistory(),
    routes: [
      { path: "/", component: Dashboard },
      { path: "/connections", component: Connections },
      { path: "/connections/edit", component: ConnectionEdit },
      { path: "/connection-manager", component: ConnectionManager },
      { path: "/llm", component: Llm },
      { path: "/llm/edit", component: LlmEdit },
      { path: "/agent-config", component: AgentConfig },
      { path: "/agent-config/edit", component: AgentConfigEdit },
      { path: "/services", component: RoleService },
      { path: "/services/edit", component: ServiceEdit },
      { path: "/planers", component: Planers },
      {
        path: "/planers/edit",
        component: PlanerEdit,
        props: (route) => ({
          planerId: typeof route.query.id === "string" ? route.query.id : undefined,
        }),
      },
      { path: "/graphs", component: Graphs },
      { path: "/tasks", component: Tasks },
      { path: "/scheduled-tasks", component: ScheduledTasks },
      { path: "/logs", component: Logs },
      { path: "/commands", component: Commands },
      { path: "/permission-groups", component: Permissions },
      {
        path: "/chat",
        component: Chat,
        props: (route) => ({
          agentId: typeof route.query.agent_id === "string" ? route.query.agent_id : undefined,
          sessionId: typeof route.query.session_id === "string" ? route.query.session_id : undefined,
        }),
      },
      { path: "/data-explorer", component: DataExplorer },
      { path: "/data-explorer/models", component: ModelStatistics },
      { path: "/data-explorer/services", redirect: "/data-explorer/messages" },
      { path: "/data-explorer/:capability(messages)", component: MessagesExplorer },
      { path: "/data-explorer/:capability(memories)", component: MemoriesExplorer },
      { path: "/data-explorer/:capability(images)", component: ImagesExplorer },
      { path: "/data-explorer/:capability(contexts)", component: ContextsExplorer },
      { path: "/data-explorer/:capability(messages|memories|images)/library/:libraryId", component: DataExplorerDetail },
      { path: "/data-explorer/models/:modelId", component: ModelUsageDetail },
      { path: "/data-explorer/:serviceId/:capability(messages|memories|images|contexts)", component: DataExplorerDetail },
      { path: "/settings", component: Settings },
      { path: "/api-keys", component: ApiKeys },
      { path: "/model-weights", component: ModelWeights },
      { path: "/plugins", component: Plugins },
    ],
  });

  const app = createApp(AdminApp);
  app.use(router);
  app.use(TDesignVueNext);
  app.mount("#app");
}

main().catch((e) => {
  console.error("Fatal startup error:", e);
  alert("应用启动失败，请查看控制台。");
});
