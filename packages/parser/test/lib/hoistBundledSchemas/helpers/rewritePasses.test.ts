import { describe, expect, it } from 'vitest';

import {
  addExternalNameCandidate,
  createExternalSchemaNameResolver,
  registerExternalSourcePath,
} from '../../../../src/lib/hoistBundledSchemas/helpers/externalResolver.js';
import { createSchemaRegistry } from '../../../../src/lib/hoistBundledSchemas/helpers/registry.js';
import {
  collectSchemaTargets,
  rewriteDiscriminatorMappings,
  rewriteInlineExternalSchemasToComponentRefs,
  rewriteLocalSchemaRefsToComponents,
  rewriteSchemaRefsFromSourceTemplates,
} from '../../../../src/lib/hoistBundledSchemas/helpers/rewritePasses.js';

describe('rewrite passes', () => {
  it('collects schema targets from schema-context usage and skips component roots', () => {
    const external = { type: 'object' };
    const root = {
      components: { schemas: { External: external } },
      properties: {
        external,
      },
      examples: {
        external,
      },
    };

    const targets = collectSchemaTargets(root, new Map<object, string>([[external, '/spec/schemas/External.yaml']]));

    expect(targets).toHaveLength(1);
    expect(targets[0]).toMatchObject({ sourcePath: '/spec/schemas/External.yaml', value: external });
  });

  it('rewrites local schema refs to component refs', () => {
    const petSchema = { type: 'object' };
    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {
        '/pets': {
          get: {
            responses: {
              '200': {
                content: {
                  'application/json': {
                    schema: petSchema,
                  },
                },
              },
            },
          },
        },
      },
      components: { schemas: {} },
      properties: {
        pet: {
          $ref: '#/paths/~1pets/get/responses/200/content/application~1json/schema',
        },
      },
    };

    const resolver = createExternalSchemaNameResolver();
    addExternalNameCandidate(resolver, petSchema, 'Pet');

    const registry = createSchemaRegistry(root);
    rewriteLocalSchemaRefsToComponents(root, registry, resolver);

    expect(root.properties.pet.$ref).toBe('#/components/schemas/Pet');
    expect(root.components.schemas.Pet).toBe(petSchema);
  });

  it('rewrites inline external-equivalent schemas to refs and preserves summary', () => {
    const canonical = { type: 'object', properties: { id: { type: 'string' } } };
    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {},
      components: { schemas: {} },
      properties: {
        user: {
          type: 'object',
          properties: { id: { type: 'string' } },
          summary: 'User shape',
        },
      },
    };

    const resolver = createExternalSchemaNameResolver();
    addExternalNameCandidate(resolver, canonical, 'User');

    const registry = createSchemaRegistry(root);
    rewriteInlineExternalSchemasToComponentRefs(root, registry, resolver);

    expect(root.properties.user).toStrictEqual({
      $ref: '#/components/schemas/User',
      summary: 'User shape',
    });
  });

  it('rewrites discriminator mapping filenames to component refs', async () => {
    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {},
      components: {
        schemas: {
          EventBase: {
            type: 'object',
            discriminator: {
              propertyName: 'kind',
              mapping: {
                card: 'CardEvent.yaml',
              },
            },
          },
        },
      },
    };

    const resolver = createExternalSchemaNameResolver();
    const cardSchema = { type: 'object' };
    addExternalNameCandidate(resolver, cardSchema, 'CardEvent');
    registerExternalSourcePath(resolver, '/spec/schemas/CardEvent.yaml', cardSchema);

    const registry = createSchemaRegistry(root);
    await rewriteDiscriminatorMappings(root, registry, resolver);

    expect(root.components.schemas.EventBase.discriminator.mapping.card).toBe('#/components/schemas/CardEvent');
    expect(root.components.schemas.CardEvent).toBe(cardSchema);
  });

  it('rewrites schemas from source templates back to component refs', async () => {
    const sourcePath = '/spec/schemas/EventBase.yaml';
    const childSourcePath = '/spec/schemas/CardEvent.yaml';

    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {},
      components: {
        schemas: {
          EventBase: {
            properties: {
              event: {
                type: 'object',
                summary: 'from bundled output',
              },
            },
          },
        },
      },
    };

    const registry = createSchemaRegistry(root);
    const resolver = createExternalSchemaNameResolver();

    resolver.sourcePathByComponentName.set('EventBase', sourcePath);
    resolver.schemaBySourcePath.set(sourcePath, {
      properties: {
        event: {
          $ref: './CardEvent.yaml',
        },
      },
    });

    const cardSchema = { type: 'object' };
    addExternalNameCandidate(resolver, cardSchema, 'CardEvent');
    registerExternalSourcePath(resolver, childSourcePath, cardSchema);

    await rewriteSchemaRefsFromSourceTemplates(root, registry, resolver);

    expect((registry.componentSchemas.EventBase as Record<string, unknown>).properties).toStrictEqual({
      event: {
        $ref: '#/components/schemas/CardEvent',
        summary: 'from bundled output',
      },
    });
    expect(root.components.schemas).toBe(registry.componentSchemas);
  });

  it('rewrites external schema refs independently of dependency depth', async () => {
    const aSourcePath = '/spec/schemas/A.yaml';
    const bSourcePath = '/spec/schemas/B.yaml';
    const cSourcePath = '/spec/schemas/C.yaml';
    const aSchema = {
      type: 'object',
      properties: {
        child: {
          $ref: './B.yaml',
          description: 'B from A',
        },
      },
    };
    const bSchema = {
      type: 'object',
      properties: {
        child: {
          $ref: './C.yaml',
          summary: 'C from B',
        },
      },
    };
    const cSchema = { type: 'object' };
    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {},
      components: {
        schemas: {
          A: aSchema,
        },
      },
    };

    const registry = createSchemaRegistry(root);
    const resolver = createExternalSchemaNameResolver();
    resolver.componentNameBySourcePath.set(aSourcePath, 'A');
    resolver.sourcePathByComponentName.set('A', aSourcePath);
    registerExternalSourcePath(resolver, aSourcePath, aSchema);
    registerExternalSourcePath(resolver, bSourcePath, bSchema);
    registerExternalSourcePath(resolver, cSourcePath, cSchema);

    await rewriteSchemaRefsFromSourceTemplates(root, registry, resolver);

    expect(root.components.schemas.A.properties.child).toStrictEqual({
      $ref: '#/components/schemas/B',
      description: 'B from A',
    });
    expect(root.components.schemas.B.properties.child).toStrictEqual({
      $ref: '#/components/schemas/C',
      summary: 'C from B',
    });
    expect(root.components.schemas.C).toStrictEqual(cSchema);
  });

  it('stops after rewriting circular external schema refs', async () => {
    const aSourcePath = '/spec/schemas/A.yaml';
    const bSourcePath = '/spec/schemas/B.yaml';
    const aSchema = {
      type: 'object',
      properties: {
        child: {
          $ref: './B.yaml',
        },
      },
    };
    const bSchema = {
      type: 'object',
      properties: {
        parent: {
          $ref: './A.yaml',
        },
      },
    };
    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {},
      components: {
        schemas: {
          A: aSchema,
        },
      },
    };

    const registry = createSchemaRegistry(root);
    const resolver = createExternalSchemaNameResolver();
    resolver.componentNameBySourcePath.set(aSourcePath, 'A');
    resolver.sourcePathByComponentName.set('A', aSourcePath);
    registerExternalSourcePath(resolver, aSourcePath, aSchema);
    registerExternalSourcePath(resolver, bSourcePath, bSchema);

    await rewriteSchemaRefsFromSourceTemplates(root, registry, resolver);

    expect(root.components.schemas.A.properties.child.$ref).toBe('#/components/schemas/B');
    expect(root.components.schemas.B.properties.parent.$ref).toBe('#/components/schemas/A');
    expect(Object.keys(root.components.schemas)).toStrictEqual(['A', 'B']);
  });

  it('does not rewrite inline schemas inside autogenerated underscore components', () => {
    const user = { type: 'object', properties: { id: { type: 'string' } } };
    const root: any = {
      openapi: '3.0.3',
      info: { title: 't', version: '1.0.0' },
      paths: {},
      components: {
        schemas: {
          _post_users_request: {
            type: 'object',
            properties: {
              user: {
                type: 'object',
                properties: { id: { type: 'string' } },
              },
            },
          },
        },
      },
    };

    const resolver = createExternalSchemaNameResolver();
    addExternalNameCandidate(resolver, user, 'User');

    const registry = createSchemaRegistry(root);
    rewriteInlineExternalSchemasToComponentRefs(root, registry, resolver);

    expect(root.components.schemas._post_users_request.properties.user).toStrictEqual({
      type: 'object',
      properties: { id: { type: 'string' } },
    });
    expect(root.components.schemas.User).toBeUndefined();
  });
});
