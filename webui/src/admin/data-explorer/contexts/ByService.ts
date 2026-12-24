import type { ServiceWithRuntime } from "../../../api/client";

export interface ByServiceProps {
    services: ServiceWithRuntime[];
    loading: boolean;
}
