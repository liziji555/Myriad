import { INKS, GRADIENTS, inkName, isHex, inkFill } from './inks.js'
import { lruGet, lruSet } from './lru.js'

// -------------------------------------------------------------------------
// Characters: Myriad's own avatars, small 3D models (avatar/models.js) seen from a
// three-quarter view and flattened into crisp silhouettes in a 100-unit box, with
// optional accent decals. The eyes [cx, cy, width, height, tilt] are cut out of every
// layer, so they show whatever sits behind the avatar. web/scripts/mascot-characters.mjs
// builds this table; the avatar engine turns the same models when a mark moves.
export const CHARACTERS = {
  chick: {body:'M46.4 4.3l.9-.3 1.2 .2 1.6 1.9 1 2.9 .6 5.2 1.2 1.7 8.3 1.4 5.8 1.9 6.1 3.1 5.5 4.1 4.8 5.1 3.9 6 3.2 2.7 1.1 2.3 .6 2.9-.4 13.4-.9 6.3-2.5 7.3-3.7 6.6-5.6 6.4-6.9 5.1-7.5 3.4-8.1 1.8-6.4 .3-6.4-.9-6.3-1.9-5.8-2.8-7.6-5.7-6.3-3.3-4.1-3.1-2.3-2.6-1.7-2.8-1.3-3.1-.7-2.9 .1-2.9 .7-2.3 1.2-1.8 2.5-1.7 .2-6.4 1.1-5.8 2-5.8 2.7-5.2 3.4-4.6 4-4.1 4.5-3.4 5.2-2.9 .5-1.2-.2-4.1 .7-1.4 1.7-.5 2.9 .8 1.2-.6 1.9-5.8 1.1-1.7z',paints:[['M71.5 57.6l3-.5 2.9 1.1 1.8 2.3 .6 2.9-.5 3.5-1.7 2.9-2.5 2-2.3 .8-2.3-.2-1.8-.9-1.7-2.2-.7-2.4 .2-2.9 1.1-2.8 1.7-2.1z','#FFB020',1]],eyes:[[59.8,55.3,7.8,18.4,-10.7],[80.4,49.4,5.5,18.3,-18]]},
  penguin: {body:'M42.8 4.2l6.6 0 6.9 1.9 6.4 3.6 5.4 4.9 4.9 6.4 10.6 17.9 3.3 8 1.4 7-.4 4-1.5 2.3-2.3 .4-3.5-1.8-.3 .3-2.6 9.2-4.4 9.2-.1 1.2 .8 1.1 3.7 1.8 1.5 1.1 .4 1.8-1 1.7-2.6 1.9-4.1 1.4-4 .6-8.7 .5-1.6 2-2.4 1.5-3.5 1.2-4 .7-4.6-.4-2.9-1.3-.8-1.7 .4-2.9-.5-1.2-8.9-6.5-3.5-3.6-3.5-4.5-2.3 3.6-1.7 1.7-2.3 .8-1.7-.7-1.4-1.8-1.2-2.8-1.1-7 .4-8.6 2.9-15.1 .8-9.2 1.6-6.3 2.6-6.4 4.4-6.9 5.4-5.4 6.3-3.8z',paints:[['M63.9 44.6l4-.4 3.5 .6 2.8 1.4 2.4 2.1 1.7 3 1 3.7 .2 3.5-.4 5.2-1.9 5.8-4.5 8.6-1.3 4.1-1.2 2-2.3 1.7-2.3 .9-6.9 2-2.9-.2-4.1-1.1-3.4-1.5-2.3-1.5-2-2.3-1.4-2.9-.9-3.5 .3-6.9 1.2-4.1 1.7-4 2.5-4 2.8-3.5 3.3-3.2 3.4-2.5 3.5-1.8z','#FFFFFF',0.92]],eyes:[[49.1,30.9,7.1,16.4,-12.4],[66.3,26,4.9,16.6,-25.5]]},
  fox: {body:'M63.8 4.3l1.8-.1 .9 1.1 4 26.4 1.2 3.7 2.2 3.3 4.4 4.3 2.5 3.2 2.1 3.7 1.6 4.3 4.7 2.5 2.2 2.9 .6 2.2 .1 2.1-.6 2.7-1.2 2.5-3.2 3.9-8 6-4.4 4.8-4.3 3.6-7 4.2-7.5 2.8-8.6 1.5-8-.2-4.9-.8-5.9-1.8-9.1-1.2-5.4-2.1-2.4-1.7-1.9-2.1-1.3-2.2-.5-2.2 .5-3.2 2.6-4.3-.4-7 .5-4.3 1-4.3 2.6-6.4 .7-3.8-.3-2.7-4.8-24.1 .3-1.7 1.2-.8 1.3 .3 18.1 15.5 1.6 1 1.6 .1 5.4-1.9 5.9-1.3 2.7-1.2 2.4-2.5 12.1-23.7z',paints:[['M68.9 70.9l4.2-.4 3.8 .4 2.1 1.1 1.2 2.1-.2 2.2-1.9 3.7-3.4 3.8-3.8 3.2-3.2 2.2-5.3 2.8-7.6 2.1-4.8 .5-3.8-.3-3.2-.8-2.4-1.6-.8-2.2 .6-2.7 2.4-3.2 3-2.7 5.3-3.5 5.8-2.9 6-2.3z','#FFFFFF',0.9]],eyes:[[51.4,64.6,7.7,18.4,-11.3],[72.2,58.7,5.9,18.3,-16.5]]},
  frog: {body:'M64.1 9.8l3.7 0 3.5 .9 3.5 1.8 2.8 2.5 1.9 2.9 1.2 3 .6 2.9 .2 5.3 .7 2.3 .9 1.2 4.1 2.9 2.8 2.6 2.4 2.9 1.7 3.1 1.7 5.5 0 5.9-1.6 5.8-3.1 5.9-2.8 3.5-3.5 3.6-4.1 3.4-4.7 3.1-10 4.8-11.1 3.3-11.1 1.4-5.9 0-5.2-.5-5.3-1-4.7-1.4-4.1-1.8-4.1-2.4-4.7-4-3.3-4.4-2-5.3-.5-5.3 .8-5.2 2.1-5.3 3.5-5.3 4.2-4.7 .1-1.7-.8-5.3 0-2.9 .9-3.5 1.8-3.5 2.7-3 3.4-2.2 3.5-1.2 4.1-.3 3.5 .7 3 1.2 3.5 2.6 2.9 4 .6 .3 1.5-.4 2.2-1.2 1.6-1.6 3-7.7 2.8-3.8 4.1-2.9z',eyes:[[37.1,35.7,6.3,16.4,-11.9],[73.6,25.3,6.3,16.4,-11.9]]},
  hamster: {body:'M57.4 5.1l2.4-.4 2.9 .4 2.4 1.2 1.8 1.7 1.6 3.5 .6 7 .8 2.3 1.4 1.8 5.4 4.7 3.8 4 6.2 10 6.4 8.7 2 4.1 .9 4.1-.3 4.1-1.3 3.5-2.2 3.5-2.9 2.9-10.8 7.7-8.2 6.7-7 4.2-7 2.7-8.2 1.6-8.7 0-19.2-3.5-5.9-2.1-3.9-2.7-2.9-3.5-1.8-4.1-.9-4.7-.8-15.2 .4-6.4 1.9-7.6 4.4-9.3-.1-1.7-2.1-5.3-.5-2.3 .1-2.4 .7-2.3 2.6-3.1 1.8-1.1 2.3-.7 2.3 0 2.4 .7 5.2 3.2 1.8 .7 9.3-3.5 10.5-2 2.3-1.8 4.4-7 1.4-1.2z',eyes:[[51.1,51.5,7.7,18.4,-12.7],[71.9,45.6,5.9,18.4,-19.9]]},
  owl: {body:'M67 4.3l1.1-.3 .8 .3 .8 1.5-.6 17.3 .7 3.5 1.5 2.9 4.8 6.5 4.3 7.9 2.6 6 2.3 6.9 1 5 .4 4.4-.2 3.5-1 3-1.1 1.2-1.5 .5-1.5-.2-1.4-.8-4.5 8.2-5 5.9-5.9 4.5-6.9 2.9-4 .9-4 .2-3.9-.3-4-.9-4-1.5-3.4-1.8-3.5-2.5-3.5-3.3-2.2 3.8-1.4 1.5-1.8 .9-2-.4-2.5-2.7-2-4.7-1.2-6-.3-6.9 1.2-11.4 1.7-6.5 1.2-6.9 2.4-6.9 .1-2-.6-2-6.6-13.9 0-1.5 1.1-.9 1 0 13.4 5.8 2 .6 1-.1 4.4-2.7 5-1.9 4.5-.9 6.4-.3 2-.9 1.5-1.2z',eyes:[[51.7,53.8,9.8,23,-10.6],[71.5,48.1,6.9,22.9,-17.5]]},
  ghost: {body:'M41.3 4.3l6.2-.2 6.5 1.1 6 2.4 5.4 3.7 4.2 4.5 3.3 5.5 1.9 5.5 1.3 8 4.5 2 2.4 1.6 2 2.4 .6 2-.6 1.8-1.5 1.3-5.5 1.4 1.5 14-.4 4.5-1.3 5.5 1.1 3 .2 2.5-.7 3.5-2 3-1.9 1.5-2.5 1.1-6 .2-6 5.2-4 2-2.5 .5-2.5 0-6.5-1.8-5.5 3.3-2 .6-2.5 .1-2.5-.6-2-1-3-3.1-1.2-3.5-.3-8-4-8-1.7-7-.2-.5-2 .1-1.5-.6-1.5-2-.1-2 .5-2 3.1-5-2.2-15.5-.1-5.5 .8-5 1.5-4.5 2.4-4.5 3-4 3.8-3.5 4.2-2.7 5-2.2z',eyes:[[51.3,38.7,8.4,19.2,-8.6],[69.1,33.6,5.6,19.1,-10.7]]},
  jelly: {body:'M47.4 4.2l5.7-.2 5.9 .6 5.9 1.4 5.4 2.1 4.8 2.9 4.4 3.5 3.7 4 3 4.6 2 4.3 1.4 4.8 .7 4.8-.1 4.3-1 1.6-1.9 1.7-8 4.3 8.3 27.4 .3 2.1-1 2.7-1.1 1.1-1.5 .8-2.7 .1-2.6-1.4-1.3-2.2-8.4-27.4-6.6 1.5 6.8 36.1-.6 2.2-1.9 1.9-2.1 .8-2.7-.4-1.7-1.3-1.2-2.1-7.2-34.9-10.9 1.3 2 34.1-.7 2.2-1.3 1.4-1.6 .8-2.1 .3-1.6-.5-1.5-.9-1.5-2.7-2.3-33.9-8.7-.4-4.3-.6-3.2-.9-2.4-1.3-.9-1.6-1.2-5.4-.3-4.3 .2-4.3 1.4-6.5 2.4-5.9 3.7-5.9 4.6-5.1 5.4-4.3 6.4-3.5 6.5-2.4z',eyes:[[56,35.8,7.7,18.3,-13.4],[75.1,30.3,5.8,18.4,-22.9]]},
  mushroom: {body:'M54.1 4l7.6 .3 6.8 1.1 6.4 1.9 5.8 3 4.4 3.3 3.5 4.1 2.3 4.9 .8 4.9-.1 2.9-.7 3.5-.9 2.1-1.4 1.6-3 2-4.4 2.2-11.2 4.1 5.8 27.1 .2 4.4-.7 3.9-1 2.9-1.6 2.9-4.2 4.6-5.4 3-2.9 .9-3.4 .4-5.4-.6-5.4-2.2-4.4-3.6-3.1-4.4-1.4-3.4-.6-3.5-1.8-26.4-.3-.4-12.8-.3-4.9-.9-2.9-1.1-1.8-1.7-2.2-3.6-1.1-3.7-.4-3.4 .7-5.9 2.6-5.8 4.2-5.4 5.8-5.1 7-4.2 8.1-3.3 8.8-2.2z',paints:[['M58.8 8.4l3.4-.3 3.8 .8 2.3 1.5 .6 1 0 .9-.9 1-1.9 .6-2.5 0-2.9-.7-2.5-1.3-1.1-1.5 .2-1zM41.1 21.1l2 0 1.7 .5 1.4 1.5 .5 1.5 0 .9-1.3 2.5-1.8 1.3-2 .5-1.9-.3-1.5-.8-1.1-1.2-.4-1.5 .3-1.9 .7-1.1 1.5-1.1z','#FFFFFF',0.9]],eyes:[[56,60.3,7.2,16.3,-8.5],[68.4,56.8,4.5,16.2,-11.4]]},
  dumpling: {body:'M43.9 16.3l3.6 0 4.5 1.7 4-1.1 2.9-.3 2.8 .4 4.6 1.5 6.8-.3 2.9 .8 2.8 1.9 10.9 10.6 2.8 4.1 1.9 4.1 1.3 5.2 .3 5.1-.8 5.7-1.7 5.1-3.1 5.7-3.7 2.9-9 4.1-12.3 3.9-14.5 3.4-15.4 2.4-12.6 .6-3.9-.3-3.5-.9-3.5-3-3.3-3.9-2.3-4-1.6-4.6-.7-4.6 0-4.5 .9-5.2 1.6-4.5 3.8-6.8 5.7-7 12-9 7.1-2.9 5.4-4.7z',eyes:[[56.3,59.1,7.5,18.1,-9.7],[76.6,53.3,6.3,18.1,-11]]},
  pudding: {body:'M45.6 4l2 .2 2.2 .7 9.1 5.1 3.6 3.2 6.3 7.5 .6 1.9 .2 4.5 10.1 28.4 1.4 7.3-.3 6.3-1.4 5.9-2.4 5.4-3.6 5-4.4 4.1-5.2 3.3-5.8 2.2-5.9 .9-6.3-.2-5.9-1.4-5.5-2.5-4.9-3.5-4.1-4.4-3.3-5.3-2.2-5.8-1-5.9 1.8-32.6-1-5 .4-2.7 4.5-9.5 2.2-3 2.3-2.4 5.8-3.8 7.7-3.3z',paints:[['M45.1 4.5l2.5-.2 2.2 .6 8.2 4.5 2.2 1.7 3.7 3.8 4.9 5.8 .6 1.9-.1 4.5-2.3 2.2-3.6 1.8-5 1.8-6.8 1.6-7.2 1.2-7.2 .6-6.8 0-4.5-.5-.9-2.8-.5-.5 0-1.4 .9-1.3 0-.9 .9-1.8 0-1.4 .5-.4 0-1.4 2.3-5.4 3.1-4.1 0-.4 3.2-3.2 4.9-3.1 2.3-2.2z','#6B3A1E',0.85]],eyes:[[53.9,52.2,7.8,18.4,-10.3],[68.7,48,5.5,18.3,-16.5]]},
  slime: {body:'M49.4 7.4l3.7-.5 3.9 .8 3.4 2 3.2 3.3 11.5 18 1.7 3.9 2.5 7.9 1.8 3.4 2.4 2.2 7.3 4.4 3.6 4.1 1.1 2.2 .5 2.9-.2 2.8-.8 2.8-1.9 3.4-2.3 2.9-3.4 3.2-3.9 3-9.6 5.2-11.8 4.3-12.4 2.6-12.4 .9-11.8-.9-5-1.1-4.5-1.5-6.3-3.4-2.5-2.3-1.6-2.2-1.1-2.3-.5-2.8 .2-2.8 .8-2.8 2.7-4.5 7-7.4 2.6-3.9 1.2-4.5 .6-9 .8-4.5 1.9-5.1 2.6-4.5 4.5-5 7.3-5.7 7-6.2 3.2-2.1z',eyes:[[53.3,54.5,8.4,19.5,-9.4],[71.5,49.7,6.1,19.4,-14.3]]},
  seal: {body:'M61.3 8.9l4.5-.5 5 .4 4.5 1.3 3.8 1.9 3.4 2.5 3.3 3.5 2.3 3.7 1.8 4.4 .9 5.6-.3 10 .6 1.7 2.9 4.5 1.2 2.7 .7 3.4 0 3.3-1.3 5-2.7 4.7-3.8 4.4-5.9 4.8 0 1.1 1.2 3.9-.4 1.7-1.6 1.2-2.8 .7-3.3 0-10.6-1.1-9.5 1.5-8.3 .5-8.9-.6-10.6-2.3-2.8 1-6.1 4.6-4.5 2.2-5 1-3.3-.8-1.1-1.1-.5-1.2-.1-1.7 .7-2.2 2.1-3.5 4.7-4.9 1.2-2.2 0-2.8-1.4-6.1 0-3.3 1.1-4.5 2.3-4.4 3.8-4.5 5-4.2 5.9-3.6 7.4-3.3 2.2-1.7 2.1-3.3 2.8-9.5 3.5-5.6 2.8-2.8 3.3-2.4 3.9-2z',eyes:[[70.2,34.4,7.1,16.5,-9.4],[84.6,31.4,4.9,16.3,-13.3]]},
  snail: {body:'M86.7 4.5l2-.3 1.1 .7 .6 1.1-1.3 11.9 .6 2.3 3.1 5.6 .8 3.3 .4 24 1.7 7.9 .3 3.3-.8 3.9-2.4 3.9-3 2.5-3.9 1.7-9.5 1.4-56.5 17.8-2.8 .4-2.4-.3-2.6-.9-2.2-1.5-2.5-3.2-1.1-3.9 .3-3.9 1.6-3.4 1.7-1.9 2.2-1.5 13.2-4.4 2-1.1 .1-.6-.6-.5-8-3.6-5.5-4.2-2.6-2.8-2.3-3.4-3-6.7-1.3-7.3 0-3.9 .5-3.9 2.4-7.2 1.9-3.4 2.5-3.4 4.6-4.3 5.1-3.1 5.6-2.1 6.1-1 6.1 .3 5.6 1.3 5.6 2.6 4.9 3.5 4.1 4.5 3 5.1 2.1 5.5 .9 5.6-.1 5.6-1.1 5-2.8 6.8-4.6 6.1 .3 .4 1.2-.1 10-3.2 1.3-1 .9-2.2-.2-24.6 .4-2.8 1.4-3.4 0-1.1-.3-1.7-4.4-10 .1-1.7 .8-1.1 1.1-.4 1.1 .1 1.2 .7 4.3 9.6 1.3 1.3 5-1.3 1.7-1.3 .7-2 1.2-8.4z',paints:[['M46 25.2l3-.3 2.8 .3 2.8 1 2.8 1.9 2.2 2.5 1.7 3 1 3.3 .4 3.4-.1 3.3-.9 3.9-1.5 3.4-1.8 2.8-2.7 2.8-2.8 1.8-2.8 1.2-3.3 .5-2.8-.2-2.8-.9-2.3-1.3-2.2-1.9-1.8-2.6-1.3-2.8-.7-2.2-.4-3.9 .3-3.4 .8-3.3 2.8-5.6 1.8-2.2 2.4-2.1 2.8-1.5zM48.6 31.3l2.1-.1 2.2 .4 3.4 2.1 2.4 3.8 .7 4.5-.9 5-2.2 3.7-3.4 2.8-2.2 .9-2.3 .2-3.8-.9-2.7-2.2-1.9-3.4-.7-4.5 .6-3.9 2-3.9 3.2-3.1z','#000000',0.2]],eyes:[[84.8,41.3,5.4,12.4,-8.5],[92.4,38.8,2.9,12.2,-4.2]]},
  rocket: {body:'M37.7 4.3l1.5-.3 1 .3 7.2 5.8 7.2 5 3.7 3.2 2.6 3.5 1.8 3.7 1 3.9 .7 11.6 2.2 15.4 2 1.4 1.2 1.5 10.7 16.4 .3 1.9-1.3 2-2.2 .4-11.6-6.5-2.8 4.1-3 2.9-3.8 2.4-3.9 1.5-4.3 .6-4.4-.3-3.8-1.1-4.4-2.3-.5 .1-10.5 13.6-1 .8-1.7 .2-1.7-1-.6-1-.2-1.4 5.3-22.2 2.2-4.8-2.6-18.8-2.4-11.1-.2-3.4 .3-3.4 1.1-3.8 2-3.9z',paints:[['M38.5 4.3l1.6 0 6.8 5.6 8.2 5.5 3.4 3.4-.5 1.3-1.9 1.4-3.4 1.4-7.7 2-9.7 1.2-7.7-.3 .6-2.2 2.8-5.8 1-.9 1.5-2.9 0-1 2.4-4.3 .1-1 1.5-2.9z','#FFFFFF',0.88]],eyes:[[48.5,47.6,7.4,16.5,-7.5],[60,44.4,5.1,16.6,-6.1]]},
  cactus: {body:'M45.8 4.2l2.2-.2 2.2 .9 3.5 4.3 4.6 3.1 2.9 3.2 1.5 2.7 .9 2.7 2 12.2 .6-.9 .2-1.4-1.2-9.9 .9-3.1 2.2-2.3 2.7-1 2.7 .2 2.7 1.4 1.4 1.7 .7 1.8 1.6 10.8 1.7 6.7 0 2.3-.6 1.8-1.2 1.8-1.4 1.2-2.7 1.2-7 1.2-1.3 .9 4.1 29.8-.3 5.4-1.8 4.9-3.3 4.1-4.4 2.8-4.9 1.4-4.5-.1-4.5-1.4-3.6-2.3-3.2-3.6-1.5-2.7-1-3.1-2.7-18.5-1.6 .2-5.4 2.4-3.6 0-2.2-1-1.8-1.6-1.1-1.8-.6-2.3-.1-6.3-1.5-10.8 .6-3.2 1.8-2.3 2.7-1.4 2.7-.2 2.7 1.1 1.6 1.5 1 1.8 1.5 9.5 .4 .8 .7-.4 .2-.9-3.2-23 .5-5.4 1.3-3.6 2.3-3.3 2.3-2.1 3.3-2.3 3.1-4z',paints:[['M46.9 4.2l2 0 1.3 .8 1.9 1.9 1.7 2.9-4.9 .9-6.3-.2 .1-1.8 1.8-3.1z','#FF5EB1',1]],eyes:[[52.3,44,7.1,16.1,-8],[63.1,40.9,4.6,16.1,-8]]},
  duck: {body:'M58.2 4.5l4.3 0 4 .7 4 1.5 3.2 1.9 3.5 2.8 2.8 3.5 1.8 3.4 2 5.3 1.1 1.7 1.8 1.1 5.1 1.3 2.3 1.6 .4 1.1-.2 1.2-1.9 2.2-4 2.2-6.1 1.9-.7 .6-.3 1.1 .7 1.8 5.2 3.3 3.4 3 3.6 5.2 1.3 3.4 .5 4-.3 3.5-1 4-1.6 3.5-2.4 3.7-2.9 3.4-3.5 3.2-8 5.5-9.4 4.3-10.2 2.9-10.9 1.2-10.4-.5-9.2-2.3-4.6-2-4-2.6-2.9-2.5-2.7-3.4-1.4-2.9-1.1-3.4-.2-8.1-4.9-8-.3-2.3 .8-1.4 1.8-.9 8.6 1.9 4-4.2 5.1-4.1 4.7-2.9 8.7-4.5 .9-1.2 .4-1.7-1.8-7.5-.1-5.2 .9-4.6 1.9-4.6 3.2-4.6 4.3-3.7 5.2-2.6z',paints:[['M83.2 24.7l1.1-.1 1.8 1.7 1.7 .9 3.4 .3 2.3 1.2 .8 1.7-.1 1.2-.7 1.1-3.4 2.5-4 1.6-3.5 .7-1.6 1.6-1.8 .7-2.9 .2-2.6-.9-1.2-1.2-.5-1.1 .1-1.2 .9-1.7 3.9-4.5z','#FF9F1C',1]],eyes:[[64.9,26.6,6.1,14.3,-11],[77.8,23.9,4.1,14.2,-18.6]]},
  tv: {body:'M58.1 4.3l1.7-.3 1.8 .7 1.3 1.8 .1 1.8-.8 1.8-2.9 3.2-4.1 9.9 .1 .4 8.6-2.4 3.6 0 10.7 3.1 2.3 1.6 2 2.7 .8 2.7 4.6 32.3-.3 3.6-1.5 3.2-2.5 2.3-2.2 1.1-6.8 2 2.8 5.4-.2 1.8-1.2 1.3-1.8 .2-1.4-.7-4-6.4-29.7 8.5-2 8.8-1.1 1-1.8 .3-1.5-.9-.7-1.3 1.1-6.8-11.5-3.4-2.7-2.2-1.8-2.9-5-34.2 .3-3.6 1.8-3.6 3.3-2.6 20-5.9-6.9-7.4-3.6-1.6-1.1-.9-.7-1.4 0-1.3 .4-1.4 .9-1.1 2.3-.7 2.4 .9 1 1.4 1 3.1 8.6 9.2 8.1-2.3 5.8-13.6 .3-5 .8-1.3z',paints:[['M75.8 35.8l1.5-.5 .5 .5 4 29.9-40.9 11.7-.4-.7-4.1-29.7z','#000000',0.18]],eyes:[[50.9,57.1,7,17.9,-8],[66.9,52.5,7,17.9,-8]]},
  planet: {body:'M44.7 21.5l3.9-.4 3.8 0 3.9 .6 3.8 1.2 5.8 2.9 4.9 4 10.1 3.6 4.1 2.1 3.6 2.4 2.7 2.4 2.1 2.5 1.4 2.4 .9 2.9 .3 2.9-.3 2.4-1.1 2.9-1.6 2.5-4.4 4.2-5.8 3.5-5.8 2.3-6.7 1.9-4.4 3.5-5.3 2.7-4.8 1.5-4.8 .6-6.3-.5-6.3-1.9-4.8-2.7-4.4-3.7-10.1-3.6-4.1-2.1-3.6-2.4-2.7-2.4-2.1-2.5-1.4-2.4-.9-2.9-.3-2.9 .5-2.9 1.1-2.7 1.7-2.6 3.6-3.5 5.3-3.3 6.3-2.7 7.2-2 3.4-2.8 3.4-2.1 3.8-1.7zM23.2 36.5l.7-.3 .5 .3-2.6 6.7-.8 6.8 .5 5.3 2.4 7.3-.5 .3-5.7-2.8-4.7-3.3-2.8-3.4-.8-2-.3-1.9 .8-3.4 2.9-3.7 4.4-3.1zM76.1 37.4l.5-.3 4.3 2 5.8 3.9 3.1 3.6 .8 2 .3 1.9-.3 1.9-.8 1.9-2.8 3.4-4.7 3.3-6.2 2.8-.5-.3 1.7-3.8 1.1-3.9 .6-5.8-.7-6.3z',eyes:[[54.4,46.8,7.9,18.3,-11.2],[70.1,42.3,5.4,18.4,-22.4]]},
  dino: {body:'M42.5 4.5l1.2-.5 1.1 .5 7.5 12.4 2.3 2.2 1.9-2.6 4.4-10.8 1.1-.9 1.3 .3 .6 1.1 2.7 11.5 1.7 3.3 2.3 2.2 6.3 3.2 5.1 3.8 4 4.5 2.8 4.8 2 5.6 .7 5.7-.3 5.7-1.5 5.7-3.3 6.8-5 6.4-6.3 5.3-7.4 4.1-7.4 2.4-7.4 1.1-6.3-.1-8.6-1.6-2.3 .2-3.9 1-19.5 8.1-1.7 0-1.7-1.3-.4-2.1 7.3-21.7 .6-5.2-.6-9.1 .8-5.7 2.7-7.4 2.2-3.8 3.1-4.2 .9-2.3 .4-4.6 .1-13.7 1.2-1.1 1.1 .3 8 8.8 1.2 .8 .5-.1 1.7-3.6z',eyes:[[59.8,51.2,7.6,18.4,-13.5],[77.3,46.1,5.9,18.4,-19.8]]},
  taiji: {body:'M48.6 4.1l9 .4 8.1 2.1 4.1 1.8 4 2.3 6.9 5.6 5.6 7 4 7.5 2.6 8.7 .9 9.3-.9 9.3-2.6 8.8-4.2 8.1-5.4 7-6.9 5.9-7.5 4.3-8.7 2.9-8.8 .9-8.1-.8-8.1-2.5-7.6-4.2-6.4-5.5-5.3-6.8-3.8-7.6-2.5-8.7-.8-8.7 .8-8.8 2.5-8.7 3.9-7.9 5.2-7 6.4-5.8 7.6-4.7 8.1-3z',paints:[['M37.2 19.2l.6-.6 .5 .6-.2 4.1 .6 5.2 1.1 4.6 1.5 4.1 3.9 7 4.8 5.4 5.2 3.7 5.8 2.1 5.3 .3 7.5-1.3 4.7 .6 4.1 2.3 1.7 2 1.2 2.1 .9 3.7-.1 4.7-1.1 4-2.1 4.4-2.1 3.2-5.4 5.2-3.5 2.4-4.7 2.5-6.9 2.1-5.8 .5-6.4-.6-6.4-2.1-5.9-3.4-4.6-4.3-3.9-5.2-3-5.8-2.2-7-1-7 .2-7.5 1.1-7 2.2-7 3.3-7 4.1-5.8zM71.4 70.3l2.4 .6 1.2 1.5 .2 2.6-.6 2.3-1.9 2.7-2.4 1.8-2.3 .9-2.3-.4-1.2-1.2-.4-1.5 0-1.7 .7-2.3 2.7-3.5 1.7-1.1z','#FFFFFF',1]],eyes:[[68.8,31.2,6.3,17.9,-22.4],[81.8,31.8,4.6,17.9,-23.8]]},
  taijiNight: {body:'M48.6 4.1l9 .4 8.1 2.1 4.1 1.8 4 2.3 6.9 5.6 5.6 7 4 7.5 2.6 8.7 .9 9.3-.9 9.3-2.6 8.8-4.2 8.1-5.4 7-6.9 5.9-7.5 4.3-8.7 2.9-8.8 .9-8.1-.8-8.1-2.5-7.6-4.2-6.4-5.5-5.3-6.8-3.8-7.6-2.5-8.7-.8-8.7 .8-8.8 2.5-8.7 3.9-7.9 5.2-7 6.4-5.8 7.6-4.7 8.1-3z',paints:[['M37.2 19.2l.6-.6 .5 .6-.2 4.1 .6 5.2 1.1 4.6 1.5 4.1 3.9 7 4.8 5.4 5.2 3.7 5.8 2.1 5.3 .3 7.5-1.3 4.7 .6 4.1 2.3 1.7 2 1.2 2.1 .9 3.7-.1 4.7-1.1 4-2.1 4.4-2.1 3.2-5.4 5.2-3.5 2.4-4.7 2.5-6.9 2.1-5.8 .5-6.4-.6-6.4-2.1-5.9-3.4-4.6-4.3-3.9-5.2-3-5.8-2.2-7-1-7 .2-7.5 1.1-7 2.2-7 3.3-7 4.1-5.8zM71.4 70.3l2.4 .6 1.2 1.5 .2 2.6-.6 2.3-1.9 2.7-2.4 1.8-2.3 .9-2.3-.4-1.2-1.2-.4-1.5 0-1.7 .7-2.3 2.7-3.5 1.7-1.1z','#141414',1]],eyes:[[68.8,31.2,6.3,17.9,-22.4],[81.8,31.8,4.6,17.9,-23.8]]},
}
// The Main Bot's taiji stays out of the picker; `taijiNight` is its dark-theme decal.
const LEGACY_SHAPES = new Set(['taiji', 'taijiNight'])
// Myriad maps stored legacy names itself (api/mascotShapes.ts).
export const SHAPE_ALIASES = Object.freeze({})
export const PICKER_SHAPES = Object.keys(CHARACTERS).filter(id => !LEGACY_SHAPES.has(id))
export const PICKER_COLUMNS = 5
export const DEFAULT_SHAPES = ['slime', 'dumpling', 'tv', 'pudding', 'rocket', 'hamster', 'ghost', 'jelly']
export const FALLBACK_SHAPE = 'slime'
export const MAIN_LOOK = Object.freeze({ shape: 'taiji', color: 'black' })
// Character colors in picker order. Black, the gradients, and the dull gray and brown
// are never defaults; the user must pick them.
export const CHARACTER_COLORS = ['black', 'brown', 'red', 'orange', 'yellow', 'green', 'cyan', 'blue', 'violet', 'magenta', 'gray', 'aurora']
export const DEFAULT_COLORS = CHARACTER_COLORS.filter(color => !['black', 'gray', 'brown'].includes(color) && !GRADIENTS[color])
export const isColor = color => isHex(color) || Object.hasOwn(INKS, color)

// Registered shapes join the characters: `body(paint)` returns SVG markup in a
// `size` box and `eyes` lists the two capsules.
export const SHAPES = {}
for (const [id, character] of Object.entries(CHARACTERS)) {
  const layers = (character.paints ?? [])
    .map(([d, fill, opacity]) => `<path d="${d}" fill="${fill}" fill-opacity="${opacity}"/>`)
    .join('')
  SHAPES[id] = { label: character.label ?? id[0].toUpperCase() + id.slice(1), size: 100, path: character.body, layers, eyes: character.eyes }
}

// The default look comes from the Bot id (FNV-1a, then mulberry32 for the
// color and murmur3's fmix32 for the shape), so it is the same on every device.
export function fnv1a(text) {
  let value = 2166136261
  for (let index = 0; index < text.length; index += 1) value = Math.imul(value ^ text.charCodeAt(index), 16777619)
  return value >>> 0
}
export function defaultColor(id) {
  const t = (fnv1a(id) + 1831565813) | 0
  let n = Math.imul(t ^ (t >>> 15), 1 | t)
  n = (n + Math.imul(n ^ (n >>> 7), 61 | n)) ^ n
  return DEFAULT_COLORS[Math.floor((((n ^ (n >>> 14)) >>> 0) / 4294967296) * DEFAULT_COLORS.length)]
}
export function defaultShape(id) {
  let value = fnv1a(id) | 0
  value = Math.imul(value ^ (value >>> 16), 73244475)
  value = Math.imul(value ^ (value >>> 13), 3266489909)
  return DEFAULT_SHAPES[((value ^ (value >>> 16)) >>> 0) % DEFAULT_SHAPES.length]
}

// A stored shape or color wins; then the id. With no Bot it is a black gumdrop.
export const colorOf = bot => (isColor(bot?.color) ? bot.color : bot?.id ? defaultColor(String(bot.id)) : 'black')
// Exact registered ids (built-in or custom) take precedence over legacy aliases.
export const resolveShape = id => (typeof id === 'string' && !Object.hasOwn(SHAPES, id) && Object.hasOwn(SHAPE_ALIASES, id) ? SHAPE_ALIASES[id] : id)
export function lookOf(bot) {
  const avatar = bot?.avatar ?? {}
  const stored = resolveShape(avatar.shape)
  return {
    shape: hasShape(stored) ? stored : bot?.id ? defaultShape(String(bot.id)) : FALLBACK_SHAPE,
    image: avatar.image,
    color: colorOf(bot),
  }
}

export const hasShape = id => typeof id === 'string' && Object.hasOwn(SHAPES, resolveShape(id))
export const shapeId = (id) => {
  const resolved = resolveShape(id)
  return typeof resolved === 'string' && Object.hasOwn(SHAPES, resolved) ? resolved : FALLBACK_SHAPE
}
export const shapeOf = id => SHAPES[shapeId(id)]
// `flat` draws the silhouette alone, for masks and selection rings.
export function bodyOf(def, paint, flat = false) {
  if (def.path) return `<g fill-rule="evenodd"><path d="${def.path}" fill="${paint}"/>${flat ? '' : def.layers}</g>`
  try { return def.body(paint) } catch { return '' }
}
const eyeMarkup = ([cx, cy, w, h, tilt]) => `<g transform="translate(${cx} ${cy}) rotate(${tilt})"><rect class="bt-eye" x="${-w / 2}" y="${-h / 2}" width="${w}" height="${h}" rx="${w / 2}"/></g>`
// A mask covering three boxes, so a bob or squash never clips the body at the edge.
export const maskBox = size => `maskUnits="userSpaceOnUse" x="${-size}" y="${-size}" width="${size * 3}" height="${size * 3}"`
export const holes = (def, eyes) => `<rect x="${-def.size}" y="${-def.size}" width="${def.size * 3}" height="${def.size * 3}" fill="#fff"/>${eyes}`

// MASK_ID stands for each mark's own mask id: a duplicate id resolves to its first
// copy, which stops painting once that copy unmounts or sits in a hidden subtree.
export const MASK_ID = '%MASK%'
let markSerial = 0
export const nextMarkSerial = () => (markSerial += 1)
const MAX_MARKUP_CACHE = 256
const MAX_MASK_CACHE = 128

export const markupCache = new Map()
export function characterMarkup(shape, color) {
  const resolved = shapeId(shape)
  const key = `${resolved}|${color}`
  let markup = lruGet(markupCache, key)
  if (markup === undefined) {
    const def = SHAPES[resolved]
    // The flat art is the rest pose; a mark that moves is drawn by the avatar engine
    // (avatar/), so the eyes here never change.
    const eyes = `<g class="bt-eyes" fill="#000">${def.eyes.map(eyeMarkup).join('')}</g>`
    const stops = GRADIENTS[color]
    const gradient = stops ? `<linearGradient id="${MASK_ID}g" gradientUnits="userSpaceOnUse" x1="18" y1="10" x2="78" y2="92">${stops.map(([offset, value]) => `<stop offset="${offset}" stop-color="${value}"/>`).join('')}</linearGradient>` : ''
    const body = `<g mask="url(#${MASK_ID})">${bodyOf(def, stops ? `url(#${MASK_ID}g)` : inkFill(color))}</g>`
    markup = `<defs>${gradient}<mask id="${MASK_ID}" ${maskBox(def.size)}>${holes(def, eyes)}</mask></defs><g class="bt-b">${def.wrap ? `<g transform="${def.wrap}">${body}</g>` : body}</g>`
    lruSet(markupCache, key, markup, MAX_MARKUP_CACHE)
  }
  return markup
}
const svgUrl = (inner, size) => `url("data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}">${inner}</svg>`)}")`
export const maskCache = new Map()
export function maskOf(shape) {
  const resolved = shapeId(shape)
  let mask = lruGet(maskCache, resolved)
  if (mask === undefined) {
    const def = SHAPES[resolved]
    const body = `<g mask="url(#e)">${bodyOf(def, '#000', true)}</g>`
    mask = svgUrl(`<mask id="e" ${maskBox(def.size)}>${holes(def, def.eyes.map(eyeMarkup).join('').replaceAll('class="bt-eye"', 'fill="#000"'))}</mask>${def.wrap ? `<g transform="${def.wrap}">${body}</g>` : body}`, def.size)
    lruSet(maskCache, resolved, mask, MAX_MASK_CACHE)
  }
  return mask
}
let shapeRev = 0
export const shapeRevision = () => shapeRev
export const bumpShapeRevision = () => { shapeRev += 1 }

export const DEFAULT_MASK = maskOf(FALLBACK_SHAPE)

/** Standalone SVG for a built-in character with concrete hex fills (no CSS variables). */
export function characterStandaloneSvg(shape, color, { dark = false, size = 32 } = {}) {
  const def = SHAPES[shapeId(shape)]
  const stops = GRADIENTS[color]
  const gradient = stops
    ? `<linearGradient id="g" gradientUnits="userSpaceOnUse" x1="18" y1="10" x2="78" y2="92">${stops.map(([offset, value]) => `<stop offset="${offset}" stop-color="${value}"/>`).join('')}</linearGradient>`
    : ''
  const fill = stops
    ? 'url(#g)'
    : isHex(color)
      ? color
      : (INKS[inkName(color)] ?? INKS.gray)[dark ? 1 : 0]
  const eyes = `<g fill="#000">${def.eyes.map(eyeMarkup).join('').replaceAll('class="bt-eye"', 'fill="#000"')}</g>`
  const body = `<g mask="url(#m)">${bodyOf(def, fill)}</g>`
  const wrapped = def.wrap ? `<g transform="${def.wrap}">${body}</g>` : body
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${def.size} ${def.size}"><defs>${gradient}<mask id="m" ${maskBox(def.size)}>${holes(def, eyes)}</mask></defs>${wrapped}</svg>`
}
