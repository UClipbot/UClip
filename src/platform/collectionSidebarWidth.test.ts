import { expect, test } from 'vitest';
import {
  collectionSidebarWidthBounds,
  resolveCollectionSidebarWidth,
} from './collectionSidebarWidth';

test('the collections sidebar defaults to 184px and stays between 156px and 280px', () => {
  expect(resolveCollectionSidebarWidth(null, 800)).toBe(184);
  expect(resolveCollectionSidebarWidth(100, 800)).toBe(156);
  expect(resolveCollectionSidebarWidth(340, 800)).toBe(280);
});

test('the sidebar fits within 45% of the workspace without overwriting the preferred width', () => {
  const preferred = 260;
  expect(collectionSidebarWidthBounds(466)).toEqual({ min: 156, max: 209 });
  expect(resolveCollectionSidebarWidth(preferred, 466)).toBe(209);
  expect(resolveCollectionSidebarWidth(preferred, 800)).toBe(260);
  expect(collectionSidebarWidthBounds(300)).toEqual({ min: 135, max: 135 });
});
