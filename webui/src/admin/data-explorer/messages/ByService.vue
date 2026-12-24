<template>
  <ServiceSplit capability="messages" :services="services" :rows="rows" :loading="loading" />
</template>

<script setup lang="ts">
import type { ByServiceProps } from "./ByService";
import ServiceSplit from "../shared/ServiceSplit.vue";

defineProps<ByServiceProps>();
</script>
