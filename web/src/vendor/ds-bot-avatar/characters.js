import { INKS, GRADIENTS, inkName, isHex, inkFill } from './inks.js'
import { lruGet, lruSet } from './lru.js'

// -------------------------------------------------------------------------
// Characters: Myriad's own avatars, small 3D models (avatar/models.js) seen from a
// three-quarter view and flattened into crisp silhouettes in a 100-unit box, with
// optional accent decals. The eyes [cx, cy, width, height, tilt] are cut out of every
// layer, so they show whatever sits behind the avatar. web/scripts/mascot-characters.mjs
// builds this table; the avatar engine turns the same models when a mark moves.
export const CHARACTERS = {
  chick: {body:'M46.2 4l1.8 .7 1 1.8 .6 3.1 0 4.3 .5 1.2 10.2 .6 8.6 2 7.9 3.8 7 5.2 3.8 4.3 3.5 5.6 1.7 1.6 .8 1.4 .9 3.1 .6 8-.3 7.9-2 8.1-3.9 7.9-5.3 6.7-6.8 5.8-7.3 4.3-8.6 3.1-8.6 1.4-7.4-.1-7.3-1.2-6.8-2.4-6.1-3.4-4.9-3.8-10.4-10.1-3.3-5.2-1.3-4.9 .1-1.9 .7-1.8 2.1-1.8 .6-7.4 1.7-6.7 2.1-5 2.8-4.6 4.3-5.4 5.5-5 5.5-3.6 7.1-3.4-.7-4.9 .6-1.9 1-.6 3.1 .5 .6-.3 2.3-5.1z',paints:[['M71.1 62.9l2.1-.5 1.8 .1 1.2 .8 .7 1.5-.4 1.8-1.5 1.9-1.8 1-1.9 .4-2.4-.6-.8-.8-.3-1.3 1-2.4z','#FFB020',1]],eyes:[[57.4,55.7,9.3,22.1,-11],[81.1,48.9,6.9,22,-16.9]]},
  penguin: {body:'M43.8 4.4l9.4-.3 5 .7 4.4 1.2 8.2 3.5 3.9 2.4 3.8 3.2 5.5 6.1 4.1 7.1 5.8 17 1.1 6.2-.2 2.6-.8 1.8-1.2 1.1-2.5 .2-2.1 5.7-3 5.6-3.1 4.4-6.3 6.9 .4 1.3 3.3 2.5 .1 1.3-1.3 1.8-3.7 1.9-5.1 1-4.4-.2-5.3-1.4-1.5 1.3-1.3 2.8-1.9 1.6-3.8 1.6-4.4 .7-3.1-.2-2.6-1-.9-1.1 0-3.2-.9-1.1-8.2-2.9-5-2.4-5.4-3.6-4.7-4.3-3.8 3.8-1.9 .3-1.7-1.1-1.7-3.1-1-4.4-.2-4.4 .5-8.8-1.2-8.8 .4-8.2 1.9-7.6 3.5-7.5 4.6-6.5 5.6-5.6 6.9-4.7 7.6-3.3z',paints:[['M62.1 22.6l5.6-.3 5.6 1.2 5 2.5 4.4 3.8 3.6 4.8 2.5 5.6 1.2 6.3 0 6.9-1 5.1-2.5 6.8-4.2 7-4.1 4.4-5.5 4.6-5 2.8-7 2.1-5.6 .2-3.8-.9-3.8-2-3.1-2.9-3-4.5-2.2-5.7-1-5-.5-5.7 .4-5.6 1-5.7 1.7-5.7 2.3-5 2.8-4.4 3.5-4 3.8-3 4.4-2.4z','#FFFFFF',0.94]],eyes:[[54.7,47.9,9.4,22,-10.2],[79,41,6.7,21.9,-15.3]]},
  fox: {body:'M64.7 4.3l1.9-.2 1.5 1.3 3.7 17 1.1 2.8 2.2 2.9 4.7 3.9 3.5 4 3 4.5 2 4.6 1.5 5.6 .5 5.7-.5 6.2-1.5 5.7-3.5 7.4-4.7 6.2-6.1 5.5-7.4 4.4-7.9 2.8-8 1.3-8.5-.3-7.9-1.8-7.9-3.7-3.7-2.5-3.1-2.9-2.9-3.2-2.4-3.6-2-3.9-1.4-4-1.2-7.4 .4-7.3 1.6-6.3 3.5-7.3 .4-2.3-2.6-19.3 1.5-1.5 1.1-.2 1.1 .4 11.4 9.7 6.2-3.3 6.2-2.2 6.3-1.2 7.8-.5 1.2-.7 1.4-1.6 6.4-13.6z',paints:[['M74.2 68.3l4.3-.4 3.4 .5 2.3 1.5 .6 1.8-.4 2.8-1.9 3.8-3.4 4.1-3.5 2.9-3.5 2.3-3.8 1.8-4 1.3-4.5 .8-4.5 .1-4-.5-3.1-1.3-1.8-1.7-.6-2.2 .6-2.3 2.7-3.4 3.3-2.7 4.7-3 6.1-2.9 5.7-2z','#FFFFFF',0.9]],eyes:[[55.5,58.8,9.3,22.1,-11],[77.3,52.5,6.9,22,-16.9]]},
  frog: {body:'M59.2 7.1l3-.5 3.8 .3 3.7 1.4 2.6 1.9 3 3.7 3.2 8 1.4 2.5 1.6 1.8 6.1 5.3 4.1 5.3 2.9 6.1 1.3 6.8-.3 7.5-2 6.8-2.1 4.3-2.3 3.7-3 3.7-3.5 3.6-8.1 5.9-9.3 4.5-9.9 2.7-10.5 1-9.9-.9-9.2-2.6-6.2-3.2-5.6-4.2-4.3-4.8-3-5.1-1.9-5.5-.8-6.2 .5-6.2 1.9-6.2 4-7.4 5.7-6.8 2.4-9.9 1.8-3.1 2.4-2.6 4.3-2.4 2.5-.6 3.1-.2 4.9 1.2 5.6 3.3 3.7-2.4 7.4-8 2.5-1.6z',paints:[['M78.6 67.1l4.1-.3 .7 .3 0 1.2-2.9 2.5-5.3 2.6-5.5 1.8-6.2 1.1-5 .2-1.4-.2-1-.6 .1-.6 1.5-1.2 4-1.9 9.8-3.3z','#000000',0.22]],eyes:[[39.4,30.7,7.9,19.7,-16.6],[70.6,21.8,7.1,19.7,-20.5]]},
  hamster: {body:'M63.1 4.5l2.8-.5 2.5 .3 2.5 1.2 1.7 1.5 1.2 1.9 .7 1.9 .3 1.8-.3 4.4 .6 1.9 5.8 4.5 3.8 3.5 3.6 4.6 2.7 4.6 2.4 6.7 1.2 7.5-.3 7.5-1.9 7.5-3.8 8.2-5.2 6.9-6.9 6.1-8.1 4.8-8.8 3.2-8.8 1.4-9.4-.3-8.8-2-8.3-3.8-3.7-2.5-3.7-3.1-3.1-3.4-2.5-3.5-2.2-3.8-1.8-4.4-1.8-8.2-.2-4.3 .3-4.4 2-8.2 4.3-9.4-2.9-5.6-.3-2.6 .4-2.5 .9-1.9 1.5-1.8 1.8-1.3 2.4-.9 2.5-.1 2.1 .4 5.4 3.1 6.9-3.7 6.9-2.5 7.5-1.4 8.2-.5 1.3-1.2 2.8-5.1 1.5-1.4z',paints:[['M74.6 61.6l4.4-.3 3.8 .7 2.5 1.5 1.6 2.5 .3 3.1-.9 3.8-1.7 3.1-3 3.8-2.7 2.5-4.3 2.9-3.7 1.9-5 1.5-4.4 .5-3.8-.3-3.1-.9-2.9-1.9-1.7-3.1 0-3.1 1.2-3.2 3.3-4.4 4.3-3.7 5-3.2 5.2-2.3z','#FFFFFF',0.85],['M91.4 50.9l1.3 .6 .5 1.3-.3 3.8-.7 1.5-1.2 1.5-1.3 .7-1.3 0-.9-.6-.7-1.3 .2-3.1 2.1-3.2zM43.6 64.7l4.1 .1 2.5 1.2 .9 1.2 .2 1.3-.5 1.2-1.2 1.3-3.2 1.6-4.4 .6-3.7-.7-2.3-1.5-.4-1.9 1.4-1.9 3.1-1.7z','#FF5E8A',0.45]],eyes:[[56.1,54.8,9.3,22.1,-11],[80.3,47.8,6.9,22,-16.9]]},
  owl: {body:'M65.5 4.4l1.7-.3 .8 .3 .7 1.2 2.2 15.1 1.3 3.9 6.2 5.4 3.4 3.6 3 4.5 2.4 5 2.7 9 1.2 6.2 .1 5.6-1 3.5-1.1 1.2-1.7 .5-2.6 5.4-2.4 3.8-3.3 4.1-3.5 3.3-3.7 2.9-4.1 2.4-8.4 3.4-5.1 1.1-5.6 .5-5-.2-5.1-.9-5-1.5-4.6-2-4.4-2.8-3.9-3.3-.6 .3-1.4 2.4-1.4 1.2-1.7 .4-1.3-.5-2.1-2.2-1.8-4-1.3-5-.5-6.2 .3-6.7 2-14.6 2.3-6.7 4.1-7.3-4-15.1 .2-1.7 1-.8 1.7 .2 12.3 7.1 6.2-3.1 6.2-2.1 6.1-1.1 6.8-.3 1.6-.9 1.7-1.6z',paints:[['M67.9 63.3l1.6-.3 1.1 .3 .7 .6 .3 1.1-.4 1.1-1 1.1-2.4 .8-1.7-.7-.4-1.2 .7-1.7z','#FFB020',1]],eyes:[[55.1,57.8,9.3,22.1,-10.8],[76.8,51.6,6.9,22,-16.2]]},
  ghost: {body:'M41.6 4.3l7.1-.2 6.8 1.3 6.3 2.6 5.8 4 4.6 4.9 3.4 5.8 2.1 5.8 1.5 7.8 3.1 1.4 1.9 1.3 1.3 1.5 .7 2.1-.2 1.1-1.1 1.3-1.5 .8-2.7 .6-.2 .4 .9 6.9-.1 5.2-.9 5.3-2.2 6.3 1.4 3.1 .2 3.2-.7 3.1-2.1 3.2-2.6 1.9-3.1 1.1-3.2 0-3.6-1.1-4.6 5.9-1.7 1.4-2.1 1-2.7 .5-3.1-.4-2.1-.8-3.2-2-3.1 3.1-2.1 1.3-2.6 .8-2.7 .2-2.6-.6-2.1-1.1-1.6-1.3-1.6-2.1-1.4-4.2 .5-5.7-.3-2.1-4.8-7.4-2.9-6.9-2.1-1-1-1.5 0-2.7 1.6-3.6-2.2-15.8 0-6.3 .8-5.2 1.9-5.3 2.5-4.7 3.4-4.2 4.1-3.7 4.7-3 5.2-2.1z',eyes:[[51.8,42.6,9.5,21.6,-8.2],[72,36.8,6.2,21.5,-9.3]]},
  jelly: {body:'M49.2 4.1l7.6 .2 7 1.4 6.8 2.9 5.7 3.7 5.1 5 3.7 5.5 2.7 6.6 1.2 6.6 0 6.6-1.2 6-2.9 7.2-2.3 2.7 4.8 16 0 2.2-.5 1.6-1.8 2.2-2.4 1.2-2.8 0-2.7-1.3-.5 .1 .8 5.5-.3 1.7-.9 1.6-1.3 1.3-2.2 1-2.2 .2-1.7-.4-2.2-1.5-1.4-2.2-4.1-18.4-1.1-2.5 0 2.8 2.7 20.8-.6 2.2-1.3 1.7-1.6 1.1-1.9 .6-2.2-.2-1.7-.6-1.6-1.3-1.2-1.8-3.2-20.4-.9-2.7-.8-.3-2.7 .3-.7 1.1 1.1 18.1-.7 2.8-1.9 2.3-2.8 1.1-2.7-.2-2.8-1.6-1.1-1.6-.5-1.7-1.2-15.9-.5-2.4-1.1-1.4-6.6-2.1-4.4-4.9-2.5-4.1-1.7-3.8-1.3-4.4-.7-4.4 .1-7.7 1.7-7.2 3.3-7 4.6-6.2 5.9-5.3 7.1-4.4 7.7-2.8z',eyes:[[55.3,40.9,9.3,22.1,-10.9],[76.5,34.8,6.9,22,-16.5]]},
  mushroom: {body:'M53.2 6.4l8.2-.1 8.3 .9 7.2 1.8 6.6 2.9 5.5 3.9 3.9 4.4 2.3 5 .8 4.9-.3 3.4-1 3.8-1.9 3.9-1.5 1.9-2.8 2.1-3.9 2-10.6 4 2.9 3.3 2.1 3.3 1.5 3.9 .9 3.9 0 4.4-.6 3.9-1.3 3.8-2.1 3.7-4.4 5.1-5.7 4-6.5 2.4-7.2 .9-5.5-.5-5-1.5-5-2.7-3.8-3.3-2.2-2.7-1.9-3.2-1.3-3.3-.8-3.9-.1-3.3 .5-3.8 2.6-7.2-12.3-.6-4.4-1-2.8-1.2-3.3-3.3-2.2-3.4-1.5-3.8-.6-4.4 1-6.1 3-6.1 4.5-5.5 6.3-5.2 7.7-4.5 8.3-3.3 8.9-2.4z',paints:[['M54.6 9.1l.4 0-.4 .6-2.4 1.1-3 .6-2.4-.1 1.3-.2 .6-.7 1.1 0 .5-.6 1.7 0 .5-.6 1.7 .2zM65.5 10.2l2.5-.5 3.9 .7 3.2 1.5 1 1.6-.9 1-1.6 .3-4.4-.7-2.3-1-1.6-1.2-.3-1.1zM41.5 20.7l2.7 .2 1.9 .9 1 1.7 0 1.7-1.2 1.9-2 1.4-2.4 .6-2.2-.2-2.7-1.5-.6-1.1 0-1.7 .9-1.6 1.2-1.1z','#FFFFFF',0.92]],eyes:[[58.5,72,8.5,19.6,-9.3],[74.9,67.3,5.8,19.5,-13.6]]},
  dumpling: {body:'M42.6 12.1l2.8-.3 3.1 .7 6.2 4.1 8 .4 8.1 1.7 5.5 2 5 2.6 5.6 4.3 4.7 5.5 3 6.2 1.3 6.2-.4 7.4-2.3 7.4-4 6.8-5.6 6.2-7.3 5.6-8 4.3-9.3 3.1-9.3 1.6-8.6 .2-8.1-1-7.4-2.2-6.8-3.3-5.6-4.2-4.5-5.3-3.2-6.2-1.4-6.2 0-5.5 1.3-6.2 2.8-6.2 3.8-5.6 4.3-4.6 5-4.1 5.5-3.5 6.8-3.3 4.3-6.1 1.9-1.5z',paints:[['M93.3 52.9l1 .2 .4 1.1-.1 1.8-.7 1.9-2.1 3.2-1.2 .7-1.3-.1-.5-.7-.3-1.3 .6-2.5 2.1-3zM39.1 68.4l3.2-.4 3.2 .4 2.1 1.2 .5 1.9-.7 1.2-1.3 1.2-3.2 1.5-4.3 .7-3.7-.5-1.2-.5-1.3-1.2 .1-1.8 2.4-2.1z','#FF5E8A',0.4]],eyes:[[56.2,53.5,9.3,22.1,-11.9],[80.1,46.7,7.1,22,-18.1]]},
  pudding: {body:'M42.7 4.2l2-.2 2.4 .8 1.9 2 1.1 3.5 5.8 1.4 4.7 2.2 4.3 2.9 3.7 3.7 2.9 4.3 10.6 20.6 2 5.1 1.1 5.2 .2 7-1 6.6-2.4 6.5-3.7 6.1-4.7 5.1-5.8 4.2-6.2 2.9-7 1.6-7.1 .2-6.5-1.1-6.5-2.4-6.1-3.8-5.2-4.8-4-5.7-2.9-6.5-1.5-6.6-.3-5.1 .5-5.1 4.5-22.5 1.8-5.6 3.1-5.1 3.8-4.3 4.5-3.2 6-2.8 .3-2.8 .6-1.8 1.3-1.5z',paints:[['M44.1 4.2l1.6 0 2.4 1.5 1 1.4 .5 2.3 .8 1.2 5.1 1 2.8 1.1 6.1 3.7 3.8 3.8 1.8 2.3 .1 .9-.4 1-2.5 2.2-2.5 3.8-1.7 1.3-1.9 .5-3.3 0-4.6-1-12.2 1.8-7 .4-8.4-.1 .1-1.5 .5-.4-.1-1.4 3.2-6.6 2.9-3.2 0-.5 3.2-3.2 .5 0 2.8-2.4 1.4-.5-.4-.5 0-4.2 .5-.4 0-1 .5-.9 2.2-2.1z','#5A3418',0.72],['M44.1 4.2l1.6 0 1.8 .9 1 1 .9 1.9 .6 2.3 .6 .5-.1 .5-1.5 .7-3.3 .7-5.7 0-.3-3.8 .5-.4 0-1 .5-.9 2.2-2.1z','#FF3E51',1]],eyes:[[54.8,52.2,9.4,22,-11.4],[72.8,47,6.5,22.1,-22.2]]},
  slime: {body:'M40 10l1.9 .1 1.8 .7 16.1 13.8 4.1 3 19.6 10.1 4.3 2.6 2.8 2.5 2.4 2.9 1.7 2.9 .9 3 .4 4.8-1.3 5.3-2.8 5.4-4.2 4.9-6.9 5.7-8 5.1-7.7 3.6-7.7 2.4-8.3 1.1-8.4 0-10.1-1.5-9-2.3-6.4-2.9-5-3.7-3.9-4.7-1.9-4.8-.4-2.9 .3-3.6 .9-3.6 1.7-3.5 4.7-6.5 13.6-15.5 2.9-4.8 8.3-17.2 1.4-1.5z',paints:[['M45.5 45.7l1.2 0 .6 .8 0 1-1.2 1.1-1.2 .1-1.1-.7-.2-.5 .7-1.3z','#FFFFFF',0.6]],eyes:[[54.9,56.7,9.4,20.6,-16],[77.8,50.2,6.8,21.7,-33.7]]},
  seal: {body:'M45.9 13.2l9.9-.4 9.7 1.5 4.9 1.6 4.2 1.9 3.7 2.1 3.6 2.7 5.5 6 4.3 7.7 2.4 1.1 1.2 2 .6 3 0 3.7-.7 4.2-1.3 4.3-3.2 6.1-5.8 7.9-4.2 4.5-3.6 3.1-4.3 3-4.9 2.6-4.8 2.1-4.9 1.5-5.5 1.2-10.3 .6-8.5-1-4.9-1.3-4.9-1.9-4.8-.6-4.1-2.3-3.9-3.6-3.1-4.3-2.2-4.9-.5-4.2-1.2-5.5-.3-4.2 .7-6.1 1.6-5.5 2.6-5.5 3.4-4.8 3.9-4.4 5.1-4.2 5.3-3.3 6.1-2.9 6.7-2.2z',paints:[['M69.7 54.6l4.3-.3 1.9 .4 1.7 1.1 .8 1.2 .3 1.8-.4 1.9-1 1.8-3.3 3.1-4.8 2.3-4.9 .5-3.7-1.2-1.2-1.2-.5-1.7 .2-1.8 .9-1.8 1.6-1.9 2.3-1.8 2.8-1.4z','#FFFFFF',0.8],['M68.5 55.2l1.3-.3 1.5 .3 .7 .6 .2 1.2-.6 1.2-1.2 1-1.8 .6-1.3-.1-1.2-.9-.1-1.2 .7-1.3z','#14171F',1]],eyes:[[53.1,45.7,9.3,21.9,-13.5],[76.6,39,6.9,22.1,-23.5]]},
  snail: {body:'M73.8 8.8l1.8-.3 2.1 .8 1.2 1.6 .3 2.1-2.4 5.7-1.6 10.9-1.2 1.7-1.5 .7-1.4-2.4 1.5-11.4-1.2-5.7 .6-2.1zM61.3 10.9l1.8-.5 1.6 .3 1.5 1.2 .8 1.6 0 2.1-1.8 4.7-.4 10.9 .4 .4 7.3 .7 6.2 2.4 5.7 3.2 4.5 3.7 3.7 4.7 2.3 5.2 1 5.2-.2 5.7-1.8 6.3-3.6 6.2-4.8 5.3-6.3 4.6-7.3 3.6-7.8 2.2-7.8 .9-7.8-.6-8.3-2.2-6.8-3.6-5.2-4.6-5.7-7.6-7.3-4.2-4.2-3.7-3.6-4.8-2.4-5.6-1-5.7 .4-5.7 .8-3.7 1.5-3.6 1.9-3.1 2.5-3.2 2.9-2.6 3.3-2.1 3.6-1.6 3.7-1.1 6.2-.5 5.7 .9 3.7 1.3 3.1 1.7 3.1 2.3 3.6 3.3 1.6 .9 2.1 .3 6.3-.7 .4-.5 .2-1.6 .3-9.3-1.5-4.7-.1-1.6 .7-1.9z',paints:[['M47.9 29.6l2.2 1.9 2.3 1.3-.8 .1-1.3-.7z','#000000',0.18]],eyes:[[63,58.7,9.4,21.8,-13.2],[83,53,6.8,22.1,-24.5]]},
  rocket: {body:'M40 4.1l1.2-.1 1.6 .6 13.9 10.4 10 8.9 4.7 5.7 3.3 5.7 2.6 6.8 1.4 6.7 .3 6.8 3.2 1.5 1.8 3.2 .7 3.6-.2 4.7-1.1 4.6-2 4.2-2.3 3-2.6 1.9-1.5 .4-1.6-.1-1.5-.8-1.6-1.5-3.7 3.9-4.6 3.2-5.2 2.4-5.2 1.1-4.2 .1-4.1-.5-8.9-3-.5 .8-.9 4.2-1.2 1.8-2 1.4-2.6 .3-3.7-1.4-3.2-2.6-2.9-4.2-1.8-4.7-.3-4.1 .7-3.2 1.6-2 3-1.6-2.7-6.2-1.7-6.8-.6-7.3 .4-6.7 1.8-7.8 3.1-6.9 7.3-12 10.2-13.3z',paints:[['M41.1 4.1l1.7 .5 14.5 11 4.7 4.5-.2 1.2-1.8 1.5-3.2 1.6-8.8 2.5-10.4 1.4-9.3-.3 .1-1 .5-.5-.1-1.1 6.3-11.9 0-1.1 3.2-6.2 1.3-1.8z','#FFFFFF',0.88]],eyes:[[52,54.3,9.4,21.9,-9.2],[70.5,49,6.5,21.8,-13]]},
  cactus: {body:'M48.5 7.3l2.5-.2 2.4 .8 2.2 2.4 1.5 4 .9 1.1 7.6 2.2 5.8 2.8 5.9 4.2 4.6 4.9 2.4-1.8 2.3-1 2.9 0 2.4 .7 1.7 1.3 1.2 1.4 .8 1.7 .4 2.4-4.2 18.6-1.8 3.5-.7 4.7-1 4.1-2.4 5.8-3.6 5.9-5.9 6.4-7.3 5-8.2 3.3-4 .9-4.7 .5-7.6-.5-7-1.8-7-3.4-6-4.6-5-5.8-3.6-6.4-2.1-1.8-1.3-1.8-8-16.9-.6-2.9 .5-2.9 2-2.9 1.9-1.3 2.4-.7 2.3 .1 2.5 .7 4.2-7.6 4.9-5.8 3.6-3.1 4.1-2.8 10.1-4.6 .8-1.2 1.9-5.2 1.2-1.3z',paints:[['M50.3 7.3l1.3 0 1.7 .6 1.9 1.8 1.1 2.3 .6 2.5-1.8 .8-3.5 .7-6.4-.1-.4-2.1 .5-.6 .1-1.8 .6-1.1 2.7-2.7z','#FF5EB1',1]],eyes:[[56.2,53.9,9.4,22.1,-10.3],[78.7,47.4,6.6,21.9,-16.5]]},
  duck: {body:'M44.1 4.4l1.7-.2 .9 .8 .8 1.9 .9 4.4 1.1 1.4 9.5 .5 8.3 1.9 7.5 3.4 7 4.9 5.4 5.7 3.9 6.3 2.7 6.9 1.1 7-.3 8.2-2 8.2-3.7 7.6-5.3 7-6.9 6.1-7.6 4.6-8.8 3.3-8.9 1.5-8.8 0-8.2-1.6-7.6-3-7-4.4-5.7-5.4-4.4-6.4-3.1-7.4-1.5-7.6 .1-6.9 1.3-7 2.3-6.3 3.6-6.3 5.3-6.3 6.6-5.5 6.9-4.1 8.9-3.4 1.2-2 1.5-5.9z',paints:[['M74.8 56.9l5.7-.6 2.6 .5 1.2 .8 1.6 3.7-.6 .6 0 1.3-3.5 3-7 3.4-6.3 1.6-6.3-.1-2.5-.8-1.7-1.4-.5-1.3 .6-1.9 3.1-3.1 6.1-3.3z','#FF9F1C',1]],eyes:[[55.5,52.2,9.3,22.1,-11.6],[79.9,45.2,6.9,22,-19.1]]},
  tv: {body:'M57.3 4.2l1.6-.2 1.8 .7 1.4 1.7 .3 1.6-.6 2.2-3.1 3.9-1.7 4.4 .1 .6 4-.8 3.8 0 14.4 3.7 2.8 1.2 2.7 2 2.2 2.2 1.8 2.7 1.6 5 4.3 31-.1 4.4-1.2 3.8-1.5 2.8-2.1 2.5-2.8 2.1-2.7 1.4-43.1 12.4-3.3 .5-3.3-.2-15-4-3.3-1.9-2.7-2.5-2.2-3.1-1.5-3.9-4.7-32.6 .2-3.8 1.1-3.9 1.5-2.8 1.7-2.2 4.4-3.3 2.8-1.2 16.8-4.9-3.3-3.9-3.6-1.9-1.3-1.4-.5-2.7 .7-1.7 1.1-1 1.1-.5 1.7-.1 2.2 1.2 .9 1.5 .7 3.9 4.5 5.3 13.6-3.7 .7-.5 2.7-7.2-.3-6.1 1-1.6z',paints:[['M83.8 33.5l1-.5 .4 .5 1.1 4.4 4.6 34.3-3.3 1.4-39.4 11.2-5.9 1.6-.6-.3-4.4-33.3-1.4-5.5z','#000000',0.16]],eyes:[[52.7,57.3,8.4,21.4,-8],[74.1,51.3,8.4,21.4,-8]]},
  planet: {body:'M45.9 18.7l5.1-.2 5.5 .6 4.9 1.5 5 2.4 5.4 4.2 4.3 4.9 8.2 3.3 6.3 4.2 3.8 4.4 1.5 4.5-.1 3.5-1.1 3-2 3-3.1 2.9-5.8 3.7-7.5 3-4.9 5.6-5.6 4.1-5.9 2.6-5.9 1.4-5.5 .2-5-.6-4.9-1.5-5-2.4-5.4-4.2-4.3-4.9-8.2-3.3-6.3-4.2-3.8-4.4-1.5-4.5 .1-3.5 1.1-3 2-3 3.1-2.9 5.8-3.7 7.5-3 4.9-5.6 5.6-4.1 5.9-2.6zM19.8 38.6l.7 0-1.6 5.9-.4 6 .5 5.5 1.6 5.4-.4 .4-5-2.5-3.6-2.8-2.3-3-.9-3 .5-3 2.4-3.3 3.4-2.9zM79.4 38.6l.4-.4 3 1.4 5.1 3.4 2.6 3 1.1 3.5-.8 3.5-2.2 3-3.8 3-5 2.6-.2-.7 1.6-6.4 .3-5-.5-5.5z',eyes:[[55.1,48.9,9.5,22.1,-10.5],[72.8,43.8,6.4,22,-19.1]]},
  dino: {body:'M34.2 7.8l1.4 .1 5.8 5 3 1.4 1.1 .2 5.8-1 5.3-.3 4.6 .2 4.6 .7 4.7 1.2 4.6 1.9 4.1 2.2 4.1 2.9 3.6 3.5 3.2 4 2.6 4.7 1.8 4.6 1.1 4.7 .4 5.2-.4 5.2-.9 4.7-1.6 4.6-2.1 4.1-2.5 3.9-3 3.6-3.6 3.5-3.9 3-4 2.5-4.7 2.2-4.6 1.6-4.7 1-9.3 .7-8.7-1.2-4.6-1.4-4.7-2-1.7-.1-3.5 .9-15.1 6.4-1.7 0-1.8-1.4-.3-2.3 6.6-18 .6-3.5-1.9-7-.7-7.5-.5-1.8-2.6-3.4-5.8-5.7-.2-1.3 1.3-1.1 7.6 1.5 1.7-.4 1.2-1 2.7-4.8 .3-2.3-.5-2.4-4.2-7.5 0-1.2 .5-.7 1.2-.3 8.1 3.8 2.3 .1 1.8-.6 4.9-3.4 .6-1.2 .4-2.9-.7-7z',paints:[['M77.6 60.6l3.9-.4 3.5 .5 2.3 1.2 1.4 2.2 .2 2.3-1.2 3.5-2.1 3.3-2.8 3.1-3 2.4-4.1 2.4-3.7 1.6-3.8 1-4.1 .4-3.4-.2-3-1-2.1-1.4-1.3-2.3-.1-2.3 1.2-2.9 2.3-2.9 4.1-3.5 5.2-3.2 5.2-2.3z','#FFFFFF',0.4]],eyes:[[60.2,51.4,9.3,22.1,-11],[82.7,45,6.9,22,-16.9]]},
  taiji: {body:'M45.3 4.2l9.3 0 8.7 1.8 8.1 3.3 7.6 5 6.3 6.2 5.1 7.5 3.6 8.7 1.8 8.7 0 9.2-1.8 8.7-3.3 8.1-5 7.6-6.2 6.3-7.5 5.1-8.7 3.6-8.7 1.8-9.2 0-8.7-1.8-8.1-3.3-7.6-5-6.3-6.2-5.1-7.5-3.6-8.7-1.8-8.7 0-9.2 1.8-8.7 3.3-8.1 5-7.6 6.2-6.3 7.5-5.1 8.7-3.6z',paints:[['M39 8.9l4.6 0 4.7 .8 4.1 1.5 4.1 2.3 3.4 2.9 3 3.5 2.3 4 1.7 4.7 .7 4.6-.1 4.6-.9 4.7-1.5 4-2.1 3.5-2.8 3.5-3.2 2.8-4.7 3.1-2.7 2.8-2.5 4.3-1.1 4.9 .1 4.1 1 3.6 1.8 3.3 2.8 3.3 3.5 2.4 3.5 1.3 3.5 .6 4.6-.3 .5 .3-6.3 2.1-8.1 1.4-8.7-.3-8.5-2.1-7.7-3.5-7-5.1-5.8-6.3-4.3-7.1-3-8.1-1.4-8.7 .4-8.7 2-8.1 3.9-8.1 5.3-7.1 7-6 6.9-3.8z','#ffffff',1],['M47 6.6l7.6 .1 7.6 1.5 6.9 2.7 6.4 3.8 5.8 5 4.8 6 3.8 6.9 2.4 7 1.2 7.5-.3 8.1-1.6 7.5-2.8 7-4 6.5-5.3 5.8-6.6 5.1-5.5 2.4-3.5 .5-3.5-.2-3.4-.9-2.9-1.5-2.8-2.1-2-2.3-1.7-2.9-1.2-3.5-.4-5.7 .6-2.9 1.1-2.9 3.4-4.7 7.6-5.5 4.3-4.9 2.1-3.5 1.4-3.5 .8-3.4 .4-4.1-.6-5.8-1.9-5.8-3-5-4.1-4.1-4.6-3.1-5.2-2-5.3-.9-6.3 .4-1-.3 5.6-1.6z','#14171f',1]],eyes:[[54.5,35.8,11.1,22.9,-35.6],[74.8,26.2,7.7,23.5,-36.1]],eyeFills:['#14171f','#ffffff']},
}
// The Main Bot's taiji stays out of the picker.
const LEGACY_SHAPES = new Set(['taiji'])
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
  SHAPES[id] = { label: character.label ?? id[0].toUpperCase() + id.slice(1), size: 100, path: character.body, layers, eyes: character.eyes, eyeFills: character.eyeFills }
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
const paintedEyes = def => (def.eyeFills ? `<g>${def.eyes.map((eye, i) => eyeMarkup(eye).replace('class="bt-eye"', `fill="${def.eyeFills[i]}"`)).join('')}</g>` : '')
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
    const eyes = def.eyeFills ? '' : `<g class="bt-eyes" fill="#000">${def.eyes.map(eyeMarkup).join('')}</g>`
    const stops = GRADIENTS[color]
    const gradient = stops ? `<linearGradient id="${MASK_ID}g" gradientUnits="userSpaceOnUse" x1="18" y1="10" x2="78" y2="92">${stops.map(([offset, value]) => `<stop offset="${offset}" stop-color="${value}"/>`).join('')}</linearGradient>` : ''
    const body = `<g mask="url(#${MASK_ID})">${bodyOf(def, stops ? `url(#${MASK_ID}g)` : inkFill(color))}</g>${paintedEyes(def)}`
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
  const eyes = def.eyeFills ? '' : `<g fill="#000">${def.eyes.map(eyeMarkup).join('').replaceAll('class="bt-eye"', 'fill="#000"')}</g>`
  const body = `<g mask="url(#m)">${bodyOf(def, fill)}</g>${paintedEyes(def)}`
  const wrapped = def.wrap ? `<g transform="${def.wrap}">${body}</g>` : body
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${def.size} ${def.size}"><defs>${gradient}<mask id="m" ${maskBox(def.size)}>${holes(def, eyes)}</mask></defs>${wrapped}</svg>`
}
