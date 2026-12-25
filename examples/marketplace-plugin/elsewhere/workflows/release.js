export const meta = {
  name: '{{ns:release}}',
  description: 'Cut a release from the declared workflows path',
  whenToUse: 'when the plugin manifest lists a second workflows directory',
  phases: [{ title: 'Cut' }],
}

phase('Cut')
const tag = await agent('Compute the next release tag and create it.')
return { tag }
