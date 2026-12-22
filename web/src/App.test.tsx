import { render, screen } from '@testing-library/react'
import { expect, test } from 'vitest'
import App from './App.tsx'

test('the page has a level-one heading PatchFleet', () => {
  render(<App />)

  expect(
    screen.getByRole('heading', { level: 1, name: 'PatchFleet' }),
  ).toBeDefined()
})
