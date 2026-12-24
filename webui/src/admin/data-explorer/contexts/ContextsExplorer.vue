<template>
  <section class="page library-page">
    <AdminPageHeader :breadcrumbs="[{ label: '数据检索', to: '/data-explorer' }, { label: '上下文' }]" />
    <t-tabs v-model="tab">
      <t-tab-panel value="overview" label="总览" />
      <t-tab-panel value="services" label="按 Service" />
    </t-tabs>
    <t-alert v-if="error" theme="error" :message="error" />
    <template v-if="tab === 'overview'">
      <div class="metrics">
        <div>轮次总数<strong>{{ ready.length ? totalTurns.toLocaleString() : "—" }}</strong></div>
        <div>会话数 · 已统计<strong>{{ ready.length ? total.toLocaleString() : "—" }}</strong></div>
        <div>Token 用量<strong>{{ ready.length ? totalTokens.toLocaleString() : "—" }}</strong></div>
        <div>统计完成<strong>{{ ready.length }} / {{ rows.length }}</strong></div>
      </div>
      <LibraryCharts v-if="ready.length" :rows="ready" kind="contexts" @filter="setQuery" />
    </template>
    <ByService v-if="tab === 'services'" :services="services" :loading="loading" />
    <LibraryPanel
      v-else
      v-model:query="query"
      capability="contexts"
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
import ByService from "./ByService.vue";
import { useContextsExplorerPage } from "./ContextsExplorer";

const {
  services,
  rows,
  loading,
  error,
  ready,
  total,
  totalTurns,
  totalTokens,
  refresh,
  refreshRow,
  tab,
  query,
  setQuery,
  open,
} = useContextsExplorerPage();
</script>

<style scoped lang="scss">
@use "./ContextsExplorer" as *;
</style>
