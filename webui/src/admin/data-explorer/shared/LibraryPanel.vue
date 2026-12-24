<template>
  <div class="panel">
    <div class="toolbar">
      <strong>{{ title }} · {{ filtered.length }}</strong>
      <t-select
        v-if="showPlugins"
        v-model="plugin"
        :options="plugins.map((value) => ({ value, label: value }))"
      />
      <t-input v-model="query" placeholder="搜索名称、ID 或使用者" clearable />
      <t-button variant="outline" :loading="loading" @click="refresh">刷新</t-button>
    </div>
    <div class="scroll">
      <table>
        <thead>
          <tr>
            <th>{{ contexts ? "Service" : "库名称" }}</th>
            <th>类型</th>
            <th v-if="!contexts">使用者</th>
            <th>{{ contexts ? "会话数" : "条数" }}</th>
            <th v-if="contexts">轮次 / Token</th>
            <th>{{ contexts ? "最近活动" : "最近更新" }}</th>
            <th>状态</th>
            <th>操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in filtered" :key="row.id">
            <td>
              <strong>{{ row.name }}</strong>
              <small :title="row.id">{{ row.id }}</small>
            </td>
            <td>{{ row.type }}</td>
            <td v-if="!contexts">
              <t-tag v-for="(name, index) in row.owners" :key="index" theme="primary" variant="light">
                {{ name }}
              </t-tag>
              <t-tag v-for="name in row.plugins" :key="name" theme="success" variant="light">
                {{ pluginLabel(row, name) }}
              </t-tag>
              <span v-if="!row.owners.length && !row.plugins.length">未发现引用</span>
            </td>
            <td>{{ row.stats?.total.toLocaleString() ?? "—" }}</td>
            <td v-if="contexts">{{ contextStats(row) }}</td>
            <td>{{ latestLabel(row) }}</td>
            <td>
              <t-tag variant="light" :theme="row.failed ? 'warning' : row.stats ? 'success' : 'default'">
                {{ !row.enabled ? "已停用" : row.failed ? "统计失败" : row.stats ? "正常" : "统计中" }}
              </t-tag>
            </td>
            <td>
              <t-button
                v-if="row.enabled"
                variant="text"
                theme="primary"
                @click="open(row.id)"
              >
                查看
              </t-button>
              <t-button
                v-if="row.enabled && (row.failed || row.stats)"
                variant="text"
                @click="refreshRow(row)"
              >
                {{ row.failed ? "重试" : "刷新" }}
              </t-button>
              <DatabaseArchive
                v-if="props.capability === 'messages'"
                :row="row"
                @imported="refreshRow(row)"
              />
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <p v-if="!filtered.length">{{ loading ? "加载中…" : "暂无匹配的数据源" }}</p>
  </div>
</template>

<script setup lang="ts">
import DatabaseArchive from "../messages/DatabaseArchive.vue";
import {
  useLibraryPanel,
  type LibraryPanelEmit,
  type LibraryPanelProps,
} from "./LibraryPanel";

const props = defineProps<LibraryPanelProps>();
const emit = defineEmits<LibraryPanelEmit>();
const query = defineModel<string>("query", { default: "" });
const {
  plugin,
  contexts,
  showPlugins,
  title,
  filtered,
  latestLabel,
  pluginLabel,
  contextStats,
  refresh,
  refreshRow,
  open,
} = useLibraryPanel(props, emit, query);
</script>

<style scoped lang="scss">
@use "./LibraryPanel" as *;
</style>
