import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { MessagePlugin } from "tdesign-vue-next";

type PageKey = "components" | "environment";

interface BuildInfo {
  version: string;
  build_type: string;
  composer_version: string;
}

interface InstallMetadata {
  install_command?: string;
  install_task_id?: string;
  image?: string;
  source?: string;
  host?: string;
  port?: number;
}

interface ComponentRow {
  id: string;
  name: string;
  version: string;
  component_type: string;
  installation_method: string;
  status: string;
  connection_ids?: string[];
  extra_install_metadata?: InstallMetadata;
}

interface EnvironmentService {
  service: string;
  address: string;
  detected: boolean;
}

interface EnvironmentInfo {
  os: string;
  os_detail?: string;
  docker_available: boolean;
  docker_compose_available: boolean;
  docker_daemon_available: boolean;
  binary_install_available: boolean;
  compiler_version?: string;
  http_proxy?: string;
  socks5_proxy?: string;
  services?: EnvironmentService[];
}

interface ComposerSettings {
  stack_name: string;
  persistence_name: string;
  download_proxy?: string;
}

interface TaskEvent {
  step: string;
  status: string;
  message: string;
}

interface ConnectionConfig {
  id?: string;
  config_id: string;
  kind: string;
}

interface LoginQrResult {
  qr_base64?: string;
  qr_link?: string;
  auth_key?: string;
  status?: string;
}

interface LoginStatus {
  status: string;
  message?: string;
}

interface InstallResult {
  task_id?: string;
  component?: ComponentRow;
}

const initialToken = location.hash.slice(1);
if (initialToken) {
  sessionStorage.setItem("composer-token", initialToken);
  history.replaceState(null, "", "/");
}

const token = sessionStorage.getItem("composer-token");

const names: Record<string, string> = {
  zihuan: "紫幻本体",
  mysql: "MySQL",
  sqlite: "SQLite",
  redis: "Redis",
  weaviate: "Weaviate",
  elasticsearch: "Elasticsearch",
  rustfs: "RustFS",
  napcat: "NapCat",
  wechat_pad: "WeChatPadPro",
};

const statuses: Record<string, string> = {
  installed: "已启用",
  disabled: "已停止",
  failed: "失败",
  installing: "安装中",
  command_generated: "命令已生成",
};

const methodNames: Record<string, string> = {
  docker: "Docker",
  native: "Native",
  binary: "Native",
  embedded: "内嵌数据库",
  command_docker: "Docker 安装命令",
  command_native: "Native 安装命令",
  command_binary: "Native 安装命令",
};

const titles: Record<PageKey, string> = {
  components: "组件管理",
  environment: "运行环境",
};

const descriptions: Record<string, string> = {
  environment: "查看宿主机的 Docker、Native 安装能力及本地服务，配置安装下载代理。",
};

const proxyModes = [
  { value: "none", label: "不使用代理" },
  { value: "http", label: "HTTP 代理" },
  { value: "socks5", label: "SOCKS5 代理" },
];

const statusOptions = [
  { value: "all", label: "全部状态" },
  ...Object.entries(statuses).map(([value, label]) => ({ value, label })),
];

const columns = [
  { colKey: "name", title: "组件名称", minWidth: 220 },
  { colKey: "version", title: "版本", width: 110 },
  { colKey: "installation_method", title: "安装方式", width: 160 },
  { colKey: "status", title: "状态", width: 120 },
  { colKey: "actions", title: "操作", width: 270 },
];

const serviceColumns = [
  { colKey: "service", title: "服务" },
  { colKey: "address", title: "连接地址" },
];

export function useComposerApp() {
  const buildInfo = ref<BuildInfo | null>(null);
  const page = ref<PageKey>("components");
  const components = ref<ComponentRow[]>([]);
  const loading = ref(false);
  const busy = ref(false);
  const error = ref("");
  const dialogError = ref("");
  const keyword = ref("");
  const statusFilter = ref("all");
  const environment = ref<EnvironmentInfo | null>(null);
  const exportVisible = ref(false);
  const exportTitle = ref("");
  const exportJson = ref("");
  const exportEditing = ref(false);
  const exportError = ref("");
  const exportFilename = ref("");
  const installVisible = ref(false);
  const settings = ref<ComposerSettings>({ stack_name: "zihuan", persistence_name: "zihuan-data" });
  const settingsLoading = ref(true);
  const settingsSaving = ref(false);
  const proxyMode = ref("none");
  const proxyHost = ref("");
  const configVisible = ref(false);
  const configYaml = ref("");
  const configPath = ref("");
  const selected = ref<ComponentRow | null>(null);
  const detailsVisible = ref(false);
  const progressVisible = ref(false);
  const events = ref<TaskEvent[]>([]);
  const taskError = ref("");
  const qrImage = ref("");
  const qrLink = ref("");
  const loginStatus = ref("");

  let loginTimer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;

  const pendingTasks = new Set<string>();

  // The radio owns the proxy scheme; the input only holds the host.
  const stripScheme = (value: string | undefined) => (value || "").replace(/^\w+:\/\//, "");

  function applyProxy(proxy: string | undefined) {
    const value = proxy || "";
    proxyMode.value = !value ? "none" : value.startsWith("socks5") ? "socks5" : "http";
    proxyHost.value = stripScheme(value);
  }

  const downloadProxy = computed(() => {
    const host = stripScheme(proxyHost.value.trim());
    if (proxyMode.value === "none" || !host) return "";
    return `${proxyMode.value === "socks5" ? "socks5" : "http"}://${host}`;
  });

  // Only the detected proxy of the selected type is offered as a hint.
  const detectedProxy = computed(() => {
    const proxies: Record<string, string | undefined> = {
      http: environment.value?.http_proxy,
      socks5: environment.value?.socks5_proxy,
    };
    return proxies[proxyMode.value];
  });

  const filtered = computed(() =>
    components.value.filter(
      item =>
        (statusFilter.value === "all" || item.status === statusFilter.value) &&
        `${item.name} ${names[item.component_type]}`.toLowerCase().includes(keyword.value.toLowerCase()),
    ),
  );

  const statusTheme = (status: string) =>
    ({ installed: "success", failed: "danger", installing: "primary", disabled: "warning" } as Record<
      string,
      string
    >)[status] || "default";

  const configurable = (item: ComponentRow) =>
    item.installation_method === "docker" ||
    (item.component_type === "zihuan" && item.installation_method === "native");

  async function api<T>(path: string, method = "GET", body?: unknown): Promise<T> {
    const response = await fetch(`/api/${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const value = await response.json();
    if (!response.ok) throw new Error(value.error || response.statusText);
    return value;
  }

  async function guard(action: () => unknown) {
    try {
      await action();
    } catch (failure) {
      const message = failure instanceof Error ? failure.message : String(failure);
      error.value = message;
      dialogError.value = message;
    }
  }

  async function refresh() {
    components.value = await api<ComponentRow[]>("components");
  }

  async function refreshPage() {
    loading.value = true;
    error.value = "";
    try {
      if (page.value === "components") await refresh();
      else environment.value = await api<EnvironmentInfo>("environment");
    } finally {
      loading.value = false;
    }
  }

  function changePage(value: PageKey) {
    installVisible.value = false;
    page.value = value;
    guard(refreshPage);
  }

  function openInstall() {
    error.value = "";
    installVisible.value = true;
  }

  function closeInstall() {
    installVisible.value = false;
  }

  async function installed(result: InstallResult) {
    installVisible.value = false;
    await refresh();
    if (result.task_id) await watchTask(result.task_id);
    else if (result.component) openDetails(result.component);
  }

  async function toggle(item: ComponentRow) {
    const result = await api<{ command?: string }>(
      `components/${item.id}/${item.status === "installed" ? "disable" : "enable"}`,
      "POST",
    );
    if (result.command) {
      openDetails({
        ...item,
        extra_install_metadata: { ...item.extra_install_metadata, install_command: result.command },
      });
    }
    await refresh();
  }

  async function remove(item: ComponentRow) {
    const result = await api<{ task_id?: string }>(`components/${item.id}`, "DELETE");
    if (result.task_id) await watchTask(result.task_id);
    await refresh();
  }

  async function watchTask(id: string) {
    progressVisible.value = true;
    if (pendingTasks.has(id)) return;
    pendingTasks.add(id);
    taskError.value = "";
    events.value = [];
    try {
      while (!disposed) {
        events.value = await api<TaskEvent[]>(`tasks/${id}`);
        const terminal = events.value.find(event => event.step === "finished" || event.status === "error");
        if (terminal) {
          if (terminal.status === "error") taskError.value = terminal.message;
          await refresh();
          return;
        }
        await new Promise(resolve => setTimeout(resolve, 500));
      }
    } finally {
      pendingTasks.delete(id);
    }
  }

  function openDetails(item: ComponentRow) {
    stopLogin();
    dialogError.value = "";
    selected.value = item;
    qrImage.value = "";
    qrLink.value = "";
    loginStatus.value = "";
    detailsVisible.value = true;
  }

  async function openConfig(item: ComponentRow) {
    dialogError.value = "";
    const result = await api<{ yaml: string; path: string }>(`components/${item.id}/configuration`);
    selected.value = item;
    configYaml.value = result.yaml;
    configPath.value = result.path;
    configVisible.value = true;
  }

  async function saveConfig(restart: boolean) {
    const item = selected.value;
    if (!item) return;
    busy.value = true;
    try {
      await api(`components/${item.id}/configuration`, "PUT", { yaml: configYaml.value });
      if (restart) {
        await api(`components/${item.id}/disable`, "POST");
        await api(`components/${item.id}/enable`, "POST");
        await refresh();
      }
      configVisible.value = false;
      MessagePlugin.success("配置已保存");
    } finally {
      busy.value = false;
    }
  }

  async function componentConnections(item?: ComponentRow) {
    const connections = await api<ConnectionConfig[]>("connections");
    if (!item) return connections;
    return connections.filter(connection => {
      const ids = item.connection_ids || [];
      return (
        ids.includes(connection.config_id) ||
        (connection.id !== undefined && ids.includes(connection.id))
      );
    });
  }

  async function openExport(item?: ComponentRow) {
    const connections = await componentConnections(item);
    exportTitle.value = item ? `${item.name} · 导出连接配置` : "导出全部连接配置";
    exportFilename.value = item ? `zihuan-connections-${item.id}.json` : "zihuan-connections.json";
    exportJson.value = JSON.stringify(connections, null, 2);
    exportEditing.value = false;
    exportError.value = "";
    exportVisible.value = true;
  }

  async function copyText(text: string) {
    await navigator.clipboard.writeText(text);
    MessagePlugin.success("已复制");
  }

  async function copyComponentConnections(item: ComponentRow) {
    await copyText(JSON.stringify(await componentConnections(item), null, 2));
  }

  async function runExport(action: "copy" | "save") {
    exportError.value = "";
    try {
      const value = JSON.parse(exportJson.value);
      if (
        !Array.isArray(value) ||
        value.some(
          connection =>
            !connection ||
            typeof connection !== "object" ||
            Array.isArray(connection) ||
            !connection.config_id ||
            !connection.kind,
        )
      ) {
        throw new Error("连接配置必须是包含 config_id 和 kind 的 JSON 对象数组");
      }
      const text = JSON.stringify(value, null, 2);
      if (action === "copy") await copyText(text);
      else {
        const url = URL.createObjectURL(new Blob([text], { type: "application/json" }));
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = exportFilename.value;
        anchor.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      }
    } catch (failure) {
      exportError.value =
        failure instanceof SyntaxError
          ? "JSON 格式不正确，请检查后重试"
          : failure instanceof Error
            ? failure.message
            : String(failure);
    }
  }

  function stopLogin() {
    clearTimeout(loginTimer);
  }

  async function requestQr() {
    stopLogin();
    const id = selected.value?.id;
    if (!id) return;
    const result = await api<LoginQrResult>("components/wechat_pad/login_qr", "POST", { component_id: id });
    if (result.qr_base64) {
      qrImage.value = result.qr_base64.startsWith("data:")
        ? result.qr_base64
        : `data:image/png;base64,${result.qr_base64}`;
    }
    if (/^https?:\/\//.test(result.qr_link || "")) {
      qrLink.value = result.qr_link || "";
    }

    async function poll() {
      const status = await api<LoginStatus>("components/wechat_pad/login_status", "POST", {
        component_id: id,
        auth_key: result.auth_key || "",
      });
      loginStatus.value = status.message || status.status;
      if (!["logged_in", "expired", "error"].includes(status.status) && detailsVisible.value) {
        loginTimer = setTimeout(() => guard(poll), 2000);
      }
    }

    if (result.status === "logged_in") loginStatus.value = "已登录";
    else loginTimer = setTimeout(() => guard(poll), 1500);
  }

  async function loadSettings() {
    settingsLoading.value = true;
    try {
      settings.value = await api<ComposerSettings>("settings");
      applyProxy(settings.value.download_proxy);
    } finally {
      settingsLoading.value = false;
    }
  }

  async function saveSettings() {
    settingsSaving.value = true;
    try {
      settings.value = await api<ComposerSettings>("settings", "PUT", {
        ...settings.value,
        download_proxy: downloadProxy.value,
      });
      applyProxy(settings.value.download_proxy);
      MessagePlugin.success("配置已保存，将用于后续安装");
    } finally {
      settingsSaving.value = false;
    }
  }

  // "No proxy" needs no address, so it takes effect as soon as it is selected.
  async function changeProxyMode() {
    if (proxyMode.value !== "none" || !settings.value.download_proxy) return;
    try {
      await saveSettings();
    } catch (failure) {
      applyProxy(settings.value.download_proxy);
      throw failure;
    }
  }

  onMounted(() => {
    guard(async () => {
      buildInfo.value = await api<BuildInfo>("build-info");
    });
    guard(refreshPage);
    guard(loadSettings);
  });

  onBeforeUnmount(() => {
    disposed = true;
    stopLogin();
  });

  return {
    api,
    buildInfo,
    busy,
    changePage,
    changeProxyMode,
    closeInstall,
    columns,
    components,
    configPath,
    configVisible,
    configYaml,
    configurable,
    copyComponentConnections,
    copyText,
    descriptions,
    detailsVisible,
    detectedProxy,
    dialogError,
    environment,
    error,
    events,
    exportEditing,
    exportError,
    exportJson,
    exportTitle,
    exportVisible,
    filtered,
    guard,
    installVisible,
    installed,
    keyword,
    loading,
    loginStatus,
    methodNames,
    names,
    openConfig,
    openDetails,
    openExport,
    openInstall,
    page,
    progressVisible,
    proxyHost,
    proxyMode,
    proxyModes,
    qrImage,
    qrLink,
    refreshPage,
    remove,
    requestQr,
    runExport,
    saveConfig,
    saveSettings,
    selected,
    serviceColumns,
    settings,
    settingsLoading,
    settingsSaving,
    statusFilter,
    statusOptions,
    statusTheme,
    statuses,
    stopLogin,
    stripScheme,
    taskError,
    titles,
    toggle,
    watchTask,
  };
}
