<template>
  <div class="split">
    <aside>
      <t-input v-model="query" placeholder="搜索 Service" clearable />
      <button
        v-for="item in choices"
        :key="item.config_id"
        :class="{ chosen: item === active }"
        @click="selected = item.config_id"
      >
        <strong>{{ item.name }}</strong>
        <small>{{ item.role_service_type.type }} · {{ item.enabled ? item.runtime.status : "已停用" }}</small>
      </button>
      <p v-if="!choices.length">{{ loading ? "加载中…" : "暂无匹配的 Service" }}</p>
    </aside>
    <div v-if="active" class="detail">
      <p v-if="current">
        关联库　{{ current.name }} · {{ current.type }}　{{ current.stats?.total.toLocaleString() ?? "—" }} 条
      </p>
      <DataExplorerDetail :key="capability + active.config_id" :selected-service="active.config_id" />
    </div>
  </div>
</template>

<script setup lang="ts">
import DataExplorerDetail from "../DataExplorerDetail.vue";
import { useServiceSplit, type ServiceSplitProps } from "./ServiceSplit";

const props = defineProps<ServiceSplitProps>();
const { query, selected, choices, active, current } = useServiceSplit(props);
</script>

<style scoped lang="scss">
@use "./ServiceSplit" as *;
</style>
