import { describe, expect, it } from 'vitest';

import { bundle } from '../../../src/index.js';
import { relativePath } from '../../utils.js';

describe('bundle', () => {
  it('preserves nullish example values while bundling pet schemas (example: id: null)', async () => {
    const api = await bundle(relativePath('specs/bundling/nullish-example/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.paths['/pets'].get.responses['200'].content['application/json'].schema).toStrictEqual({
      type: 'array',
      items: { $ref: '#/components/schemas/Pet' },
    });
    expect(bundledApi.paths['/pets'].get.responses['200'].content['application/json'].example).toStrictEqual({
      data: { id: null, name: 'snowball' },
    });
    expect(bundledApi.components.schemas.Pet).toStrictEqual({
      type: 'object',
      properties: {
        id: { type: 'string' },
        name: { type: 'string' },
      },
      required: ['id', 'name'],
    });
  });

  it('rewrites external refs to internal refs (example: ./components/schemas/Pet.yaml -> #/components/schemas/Pet)', async () => {
    const api = await bundle(relativePath('specs/bundling/mock-multifile/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.paths['/pets/{id}'].get.parameters[0].schema).toStrictEqual({ $ref: '#/components/schemas/Id' });
    expect(bundledApi.paths['/pets/{id}'].get.responses['200'].content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/Pet',
    });
    expect(bundledApi.components.schemas.Id).toStrictEqual({
      type: 'string',
      pattern: '^[a-zA-Z0-9_-]+$',
    });
    expect(bundledApi.components.schemas.Pet).toStrictEqual({
      type: 'object',
      required: ['id', 'name'],
      properties: {
        id: { $ref: '#/components/schemas/Id' },
        name: { type: 'string' },
        owner: { $ref: '#/components/schemas/Owner' },
      },
    });
    expect(bundledApi.components.schemas.Owner).toStrictEqual({
      type: 'object',
      required: ['id', 'email'],
      properties: {
        id: { $ref: '#/components/schemas/Id' },
        email: { type: 'string', format: 'email' },
      },
    });

    const refs = collectRefs(api);
    expect(refs.length).toBeGreaterThan(0);
    expect(refs.every(ref => ref.startsWith('#/'))).toBe(true);
    expect(refs.some(ref => ref.startsWith('#/paths/'))).toBe(false);
  });

  it('rewrites allOf path-based refs to component refs (example: ./PetBase.yaml#/allOf/... -> #/components/schemas/Owner)', async () => {
    const api = await bundle(relativePath('specs/bundling/allof-ref-hoisting/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.paths['/pets'].post.requestBody.content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/PetWithOwner',
    });
    expect(bundledApi.components.schemas.PetWithOwner).toStrictEqual({
      allOf: [
        { $ref: '#/components/schemas/PetBase' },
        {
          type: 'object',
          properties: {
            owner: {
              $ref: '#/components/schemas/Owner',
              description: 'Pet owner details',
            },
          },
        },
      ],
    });
    expect(bundledApi.components.schemas.PetBase).toStrictEqual({
      allOf: [
        { type: 'object' },
        {
          type: 'object',
          properties: {
            category: {
              $ref: '#/components/schemas/Owner',
              description: 'Pet category',
            },
          },
        },
      ],
    });
    expect(bundledApi.components.schemas.Owner).toStrictEqual({
      type: 'object',
      properties: {
        id: { type: 'string' },
        email: { type: 'string', format: 'email' },
      },
      required: ['id', 'email'],
    });
    expect(bundledApi.components.schemas.Category).toBeUndefined();

    const refs = collectRefs(bundledApi.components.schemas);
    expect(refs.length).toBeGreaterThan(0);
    expect(refs.some(ref => ref.startsWith('#/paths/'))).toBe(false);
  });

  it('rewrites discriminator mapping filenames to component refs (example: PetCreatedEvent.yaml -> #/components/schemas/PetCreatedEvent)', async () => {
    const api = await bundle(relativePath('specs/bundling/discriminator-mapping/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.paths['/pet-events'].get.responses['200'].content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/PetEventBase',
    });
    expect(bundledApi.components.schemas.PetEventBase.discriminator.mapping).toStrictEqual({
      created: '#/components/schemas/PetCreatedEvent',
      adopted: '#/components/schemas/PetAdoptedEvent',
    });

    const mappingValues = Object.values(bundledApi.components.schemas.PetEventBase.discriminator.mapping);
    expect(
      mappingValues.every((value: unknown) => typeof value === 'string' && value.startsWith('#/components/schemas/')),
    ).toBe(true);
  });

  it('keeps schemas that are only reachable through discriminator mapping component refs', async () => {
    const api = await bundle(relativePath('specs/bundling/discriminator-mapping-reachability/openapi.yaml'));
    const bundledApi: any = api;

    const mappingValues = Object.values(bundledApi.components.schemas.EventEnvelope.discriminator.mapping);
    const componentMappingValues = mappingValues.filter(
      (value: unknown): value is string => typeof value === 'string' && value.startsWith('#/components/schemas/'),
    );

    componentMappingValues.forEach(mappingValue => {
      const componentName = mappingValue.slice('#/components/schemas/'.length);
      expect(bundledApi.components.schemas[componentName]).toBeDefined();
    });
  });

  it('keeps non-schema x-doc-refs unchanged while still bundling schema refs (example: ./docs/auth.md stays as-is)', async () => {
    const api = await bundle(relativePath('specs/bundling/x-doc-refs/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi['x-doc-refs']).toStrictEqual([
      {
        id: 'purpose',
        name: 'Purpose',
        $ref: './docs/purpose.md',
      },
      {
        id: 'auth',
        name: 'Authentication',
        $ref: './docs/auth.md',
      },
    ]);
    expect(bundledApi.paths['/pets'].get.responses['200'].content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/Pet',
    });
  });

  it('preserves external components schema names while hoisting refs from bundled paths', async () => {
    const api = await bundle(relativePath('specs/bundling/external-component-name-preservation/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.paths['/pets'].get.responses.default.content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/Error',
    });
    expect(bundledApi.paths['/pets/{id}'].get.responses.default.content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/Error',
    });
    expect(bundledApi.paths['/pets/{id}'].get.responses['200'].content['application/json'].schema).toStrictEqual({
      $ref: '#/components/schemas/Pet',
    });

    expect(bundledApi.components.schemas.Error).toStrictEqual({
      type: 'object',
      properties: {
        message: { type: 'string' },
      },
      required: ['message'],
    });
    expect(bundledApi.components.schemas.Pet).toStrictEqual({
      type: 'object',
      properties: {
        id: { type: 'string' },
        owner: { $ref: '#/components/schemas/Owner' },
      },
      required: ['id', 'owner'],
    });
    expect(bundledApi.components.schemas.Owner).toStrictEqual({
      type: 'object',
      properties: {
        id: { type: 'string' },
      },
      required: ['id'],
    });

    expect(bundledApi.components.schemas.Default).toBeUndefined();
    expect(bundledApi.components.schemas.Schema).toBeUndefined();

    expect(bundledApi['x-doc-refs']).toStrictEqual([
      {
        id: 'overview',
        name: 'Overview',
        $ref: './docs/overview.md',
      },
    ]);

    const refs = collectRefs(api);
    expect(refs.length).toBeGreaterThan(0);
    expect(refs.some(ref => ref.startsWith('#/paths/'))).toBe(false);
  });

  it('hoists every external schema ref into components with canonical shape and avoids pointer-fallback names', async () => {
    const api = await bundle(relativePath('specs/bundling/canonical-hoisting/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.components.schemas.Parameters).toBeUndefined();
    expect(bundledApi.components.schemas.TagValue).toStrictEqual({ type: 'string' });
    expect(bundledApi.components.schemas.ComposedTag).toStrictEqual({
      allOf: [{ $ref: '#/components/schemas/TagValue', description: 'Field description' }],
      oneOf: [{ $ref: '#/components/schemas/TagValue', description: 'Field description' }],
      anyOf: [{ $ref: '#/components/schemas/TagValue', description: 'Field description' }],
    });
    expect(bundledApi.components.schemas.RefTag).toStrictEqual({
      $ref: '#/components/schemas/RandomTagSchema',
      description: 'Field description',
    });
    expect(bundledApi.components.schemas.TagPayload).toStrictEqual({
      type: 'object',
      properties: {
        field: {
          $ref: '#/components/schemas/RandomTagSchema',
          description: 'Field description',
        },
      },
    });

    expect(bundledApi.paths['/pets/{id}'].patch.parameters[0].schema.$ref).toBe('#/components/schemas/Id');
    expect(bundledApi.paths['/pets/{id}'].patch.requestBody.content['application/json'].schema.$ref).toBe(
      '#/components/schemas/ComposedTag',
    );
    expect(bundledApi.paths['/pets/{id}'].patch.responses['200'].content['application/json'].schema.$ref).toBe(
      '#/components/schemas/TagPayload',
    );
  });

  it('removes generated unused schemas after rewrite normalization', async () => {
    const api = await bundle(relativePath('specs/bundling/unused-schema-pruning/openapi.yaml'));
    const bundledApi: any = api;

    expect(bundledApi.components.schemas.OwnerProfile).toBeDefined();
    expect(bundledApi.components.schemas.BankRequisites).toBeDefined();
    expect(bundledApi.components.schemas.Owner).toBeUndefined();
    expect(bundledApi.components.schemas.PayoutRequisites).toBeUndefined();
  });
});

function collectRefs(input: unknown): string[] {
  if (!input || typeof input !== 'object') {
    return [];
  }

  if (Array.isArray(input)) {
    return input.flatMap(collectRefs);
  }

  return Object.entries(input).flatMap(([key, value]) => {
    if (key === '$ref' && typeof value === 'string') {
      return [value];
    }

    return collectRefs(value);
  });
}
