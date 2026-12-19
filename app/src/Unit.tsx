import type { ReactNode } from 'react';
import { Text } from '@mantine/core';

/** A unit beside its value: smaller and dimmed. */
export function Unit({ children, size = '0.7em' }: { children: ReactNode; size?: string }) {
  return (
    <Text span c="dimmed" fw={400} size={size}>
      {children}
    </Text>
  );
}
