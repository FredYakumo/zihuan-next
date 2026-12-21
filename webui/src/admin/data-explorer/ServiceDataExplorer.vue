<template>
  <section class="page library-page">
    <AdminPageHeader :breadcrumbs="[{ label: '数据检索', to: '/data-explorer' }, { label: title }]" />
    <t-tabs v-model="tab">
      <t-tab-panel value="overview" label="总览" />
      <t-tab-panel value="services" label="按 Service" />
      <t-tab-panel v-if="plugins.length" value="plugins" label="按插件" />
    </t-tabs>
    <t-alert v-if="error" theme="error" :message="error" />
    <template v-if="tab === 'overview'">
      <div class="metrics">
        <div v-if="contexts">轮次总数<strong>{{ ready.length ? ready.reduce((sum, row) => sum + (row.stats?.turns ?? 0), 0).toLocaleString() : "—" }}</strong></div>
        <div v-else>配置库数<strong>{{ rows.length }}</strong></div>
        <div>{{ contexts ? "会话数" : "记录条数" }} · 已统计<strong>{{ ready.length ? total.toLocaleString() : "—" }}</strong></div>
        <div v-if="contexts">Token 用量<strong>{{ ready.length ? ready.reduce((sum, row) => sum + (row.stats?.tokens ?? 0), 0).toLocaleString() : "—" }}</strong></div>
        <div v-else>关联 Service<strong>{{ services.length }}</strong></div>
        <div>统计完成<strong>{{ ready.length }} / {{ rows.length }}</strong></div>
      </div>
      <LibraryCharts v-if="ready.length" :rows="ready" :kind="capability" @filter="query = $event" />
    </template>
    <div v-if="tab === 'services'" class="split">
      <aside>
        <t-input v-model="query" placeholder="搜索 Service" clearable />
        <button v-for="item in choices" :key="item.config_id" :class="{ chosen: item === active }" @click="selected = item.config_id">
          <strong>{{ item.name }}</strong>
          <small>{{ item.role_service_type.type }} · {{ item.enabled ? item.runtime.status : "已停用" }}</small>
        </button>
        <p v-if="!choices.length">{{ loading ? "加载中…" : "暂无匹配的 Service" }}</p>
      </aside>
      <div v-if="active" class="detail">
        <p v-if="current && !contexts">关联库　{{ current.name }} · {{ current.type }}　{{ current.stats?.total.toLocaleString() ?? "—" }} 条</p>
        <DataExplorerDetail :key="capability + active.config_id" :selected-service="active.config_id" />
      </div>
    </div>
    <div v-else class="panel">
      <div class="toolbar">
        <strong>{{ contexts ? "会话来源" : "库列表" }} · {{ filtered.length }}</strong>
        <t-select v-if="tab === 'plugins'" v-model="plugin" :options="plugins.map(value => ({ value, label: value }))" />
        <t-input v-model="query" placeholder="搜索名称、ID 或使用者" clearable />
        <t-button variant="outline" :loading="loading" @click="refresh">刷新</t-button>
      </div>
      <div class="scroll">
        <table>
          <thead><tr><th>{{ contexts ? "Service" : "库名称" }}</th><th>类型</th><th v-if="!contexts">使用者</th>
            <th>{{ contexts ? "会话数" : "条数" }}</th><th v-if="contexts">轮次 / Token</th><th>{{ contexts ? "最近活动" : "最近更新" }}</th><th>状态</th><th>操作</th></tr></thead>
          <tbody>
            <tr v-for="row in filtered" :key="row.id">
              <td><strong>{{ row.name }}</strong><small :title="row.id">{{ row.id }}</small></td>
              <td>{{ row.type }}</td>
              <td v-if="!contexts">
                <t-tag v-for="(name,index) in row.owners" :key="index" theme="primary" variant="light">{{ name }}</t-tag>
                <t-tag v-for="name in row.plugins" :key="name" theme="success" variant="light">{{ name }}<template v-if="row.pluginServices?.has(name)">({{ row.pluginServices.get(name)?.join("、") }} 关联)</template></t-tag>
                <span v-if="!row.owners.length && !row.plugins.length">未发现引用</span>
              </td>
              <td>{{ row.stats?.total.toLocaleString() ?? "—" }}</td>
              <td v-if="contexts">{{ row.stats?.turns?.toLocaleString() ?? "—" }} / {{ row.stats?.tokens?.toLocaleString() ?? "—" }}</td>
              <td>{{ capability === "images" && row.stats?.total && !row.stats.latest ? "历史记录无时间" : formatTime(row.stats?.latest) }}</td>
              <td><t-tag variant="light" :theme="row.failed ? 'warning' : row.stats ? 'success' : 'default'">
                {{ !row.enabled ? "已停用" : row.failed ? "统计失败" : row.stats ? "正常" : "统计中" }}</t-tag></td>
              <td>
                <t-button v-if="row.enabled" variant="text" theme="primary" @click="open(row.id)">查看</t-button>
                <t-button v-if="row.enabled && (row.failed || row.stats)" variant="text" @click="refreshRow(row)">{{ row.failed ? "重试" : "刷新" }}</t-button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <p v-if="!filtered.length">{{ loading ? "加载中…" : "暂无匹配的数据源" }}</p>
    </div>
  </section>
</template>

<script setup lang="ts">
import { useRouter } from "vue-router";
import AdminPageHeader from "../components/AdminPageHeader.vue";
import DataExplorerDetail from "./DataExplorerDetail.vue";
import LibraryCharts from "./LibraryCharts.vue";
import { useServiceDataExplorer } from "./ServiceDataExplorer";

const router = useRouter();
const { capability, title, contexts, services, rows, tab, query, selected, plugin, plugins, loading, error,
  filtered, choices, active, current, ready, total, refresh, refreshRow } = useServiceDataExplorer();

function open(id: string) {
  const key = encodeURIComponent(id);
  void router.push(contexts.value ? `/data-explorer/${key}/contexts` : `/data-explorer/${capability.value}/library/${key}`);
}

function formatTime(value?: string | null) {
  if (!value) return "—";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}
</script>

<style scoped lang="scss">
@use "./ServiceDataExplorer" as *;
</style>
