<script lang="ts">
    /** Stands in for `AddressInput` in a form test: sets the three bound
     *  answers from `stubAnswer` and leaves every other prop alone. */
    import { stubAnswer } from './stubAnswer';
    import type { Party } from '../../lib/api';

    export let value: number | null = null;
    export let party: Party | null = null;
    export let confirmed = false;
    $: void $$restProps;
    $: ({ value, party, confirmed } = $stubAnswer);
</script>

<span data-testid="address-stub"></span>
