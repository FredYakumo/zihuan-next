<template>
  <section class="page library-page">
    <AdminPageHeader :breadcrumbs="[{ label: '数据检索', to: '/data-explorer' }, { label: '聊天记录' }]" />
    <t-tabs v-model="tab">
      <t-tab-panel value="overview" label="总览" />
      <t-tab-panel value="services" label="按 Service" />
      <t-tab-panel v-if="plugins.length" value="plugins" label="按插件" />
    </t-tabs>
    <t-alert v-if="error" theme="error" :message="error" />
    <template v-if="tab === 'overview'">
      <div class="metrics">
        <div>配置库数<strong>{{ rows.length }}</strong></div>
        <div>记录条数 · 已统计<strong>{{ ready.length ? total.toLocaleString() : "—" }}</strong></div>
        <div>关联 Service<strong>{{ services.length }}</strong></div>
        <div>统计完成<strong>{{ ready.length }} / {{ rows.length }}</strong></div>
      </div>
      <LibraryCharts v-if="ready.length" :rows="ready" kind="messages" @filter="setQuery" />
    </template>
    <ByService v-if="tab === 'services'" :services="services" :rows="rows" :loading="loading" />
    <ByPlugin
      v-else-if="tab === 'plugins'"
      :rows="rows"
      :plugins="plugins"
      :loading="loading"
      @refresh="refresh"
      @refresh-row="refreshRow"
    />
    <LibraryPanel
      v-else
      v-model:query="query"
      capability="messages"
      :rows="rows"
      :loading="loading"
      @open="open"
      @refresh="refresh"
      @refresh-row="refreshRow"
    />
  </section>
</template>

<script setup lang="ts">
import AdminPageHeader from "../../components/AdminPageHeader.vue";
import LibraryCharts from "../shared/LibraryCharts.vue";
import LibraryPanel from "../shared/LibraryPanel.vue";
import ByPlugin from "./ByPlugin.vue";
import ByService from "./ByService.vue";
import { useMessagesExplorerPage } from "./MessagesExplorer";

const { services, rows, loading, error, plugins, ready, total, refresh, refreshRow, tab, query, setQuery, open } =
    useMessagesExplorerPage();
</script>

<style scoped lang="scss">
@use "./MessagesExplorer" as *;
</style>
