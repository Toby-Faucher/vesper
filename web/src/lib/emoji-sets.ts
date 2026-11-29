// The emoji picker's standard emoji: a curated set per tab, each with the words search matches. Not a full emoji table
// (that would be about 50 kB): enough for a group chat. Any other symbol can still be typed into the search to use it.
// Lives in the chat chunk (EmojiPicker.svelte and the composer import it), never in the first load.

const RAW: Record<string, string> = {
  People: `
😀 grinning smile happy|😃 smiley happy|😄 smile happy laugh|😁 grin|😆 laughing|😅 sweat smile|🤣 rofl rolling laugh|😂 joy tears laugh lol
🙂 slight smile|🙃 upside down|😉 wink|😊 blush happy|😇 innocent halo|🥰 love hearts|😍 heart eyes love|🤩 star struck
😘 kiss|😋 yum tasty|😛 tongue|😜 wink tongue crazy|🤪 zany crazy|🤑 money|🤗 hug|🤭 oops giggle
🤫 shush quiet|🤔 thinking hmm|🫡 salute|🤐 zipper mouth|🤨 raised eyebrow sus|😐 neutral meh|😑 expressionless|😶 no mouth
🫠 melting|😏 smirk|😒 unamused|🙄 eye roll|😬 grimace yikes|😮‍💨 exhale sigh|🤥 lying|😌 relieved
😔 pensive sad|😪 sleepy|🤤 drool|😴 sleeping zzz|😷 mask sick|🤒 thermometer ill|🤢 nauseated sick|🤮 vomit
🥵 hot|🥶 cold freezing|🥴 woozy drunk|😵 dizzy|🤯 mind blown exploding|🤠 cowboy|🥳 party celebrate|😎 cool sunglasses
🤓 nerd|🧐 monocle|😕 confused|😟 worried|🙁 frown|😮 open mouth wow|😯 hushed|😲 astonished shocked
😳 flushed embarrassed|🥺 pleading puppy|🥹 holding back tears|😦 frowning|😧 anguished|😨 fearful scared|😰 anxious sweat|😢 cry sad tear
😭 sob crying|😱 scream|😖 confounded|😣 persevere|😞 disappointed|😓 downcast sweat|😩 weary|😫 tired
🥱 yawn bored|😤 triumph huff angry|😡 pout rage angry|😠 angry mad|🤬 cursing swearing|😈 devil smiling|💀 skull dead lol|☠️ skull crossbones
💩 poop|🤡 clown|👻 ghost|👽 alien|🤖 robot|😺 cat smile|🙈 see no evil monkey|🙉 hear no evil monkey
👋 wave hello bye|🤚 raised back hand|✋ hand stop high five|🖖 vulcan|👌 ok perfect|🤌 pinched fingers|✌️ peace victory|🤞 fingers crossed luck
🫰 snap heart|🤟 love you|🤘 rock horns metal|🤙 call me shaka|👈 point left|👉 point right|👆 point up|👇 point down
☝️ index up one|👍 thumbs up yes like +1|👎 thumbs down no dislike -1|✊ fist|👊 punch fist bump|🤛 left fist|🤜 right fist|👏 clap applause
🙌 raised hands hooray|🫶 heart hands|👐 open hands|🤲 palms up|🤝 handshake deal|🙏 pray please thanks|✍️ writing|💪 muscle strong flex
🧠 brain smart|👀 eyes look|👁️ eye|👄 mouth lips|🫦 biting lip|👶 baby|🧑 person|🤷 shrug
🤦 facepalm|🙋 raising hand|🙅 no gesture|🙆 ok gesture|💁 tipping hand|🙇 bow|🧑‍💻 technologist coder|🕺 dancing man`,
  Nature: `
🐶 dog puppy|🐱 cat kitty|🐭 mouse|🐹 hamster|🐰 rabbit bunny|🦊 fox|🐻 bear|🐼 panda
🐨 koala|🐯 tiger|🦁 lion|🐮 cow|🐷 pig|🐸 frog|🐵 monkey|🐔 chicken
🐧 penguin|🐦 bird|🦆 duck|🦅 eagle|🦉 owl|🦇 bat|🐺 wolf|🐗 boar
🐴 horse|🦄 unicorn|🐝 bee|🐛 bug|🦋 butterfly|🐌 snail|🐞 ladybug|🐢 turtle
🐍 snake|🦖 t-rex dinosaur|🐙 octopus|🦑 squid|🦀 crab|🐠 fish tropical|🐬 dolphin|🐳 whale
🦈 shark|🐊 crocodile|🦒 giraffe|🐘 elephant|🦔 hedgehog|🐾 paw prints|🌱 seedling plant|🌿 herb
🍀 four leaf clover luck|🌵 cactus|🌲 evergreen tree|🌳 tree|🌴 palm tree|🍁 maple leaf|🍂 fallen leaves autumn|🌸 cherry blossom flower
🌹 rose|🌻 sunflower|🌷 tulip|💐 bouquet|🍄 mushroom|🌍 earth globe world|🌙 moon crescent night|⭐ star
🌟 glowing star|✨ sparkles|☀️ sun sunny|🌤️ sun cloud|☁️ cloud|🌧️ rain|⛈️ storm thunder|🌈 rainbow
⚡ zap lightning|❄️ snowflake cold|☃️ snowman|🔥 fire lit hot|💧 droplet water|🌊 wave ocean|🌪️ tornado|🌋 volcano`,
  Food: `
🍏 green apple|🍎 apple red|🍐 pear|🍊 orange tangerine|🍋 lemon|🍌 banana|🍉 watermelon|🍇 grapes
🍓 strawberry|🫐 blueberries|🍒 cherries|🍑 peach|🥭 mango|🍍 pineapple|🥥 coconut|🥝 kiwi
🍅 tomato|🥑 avocado|🍆 eggplant|🥔 potato|🥕 carrot|🌽 corn|🌶️ hot pepper chili spicy|🥦 broccoli
🧄 garlic|🧅 onion|🥐 croissant|🥖 baguette bread|🍞 bread|🧀 cheese|🥚 egg|🍳 cooking fried egg
🥞 pancakes|🧇 waffle|🥓 bacon|🍗 chicken leg|🍖 meat|🌭 hot dog|🍔 burger hamburger|🍟 fries
🍕 pizza|🥪 sandwich|🌮 taco|🌯 burrito|🥗 salad|🍝 spaghetti pasta|🍜 ramen noodles|🍲 stew pot
🍛 curry rice|🍣 sushi|🍱 bento|🥟 dumpling|🍤 shrimp tempura|🍙 rice ball|🍚 rice|🍿 popcorn
🍦 ice cream soft|🍩 doughnut donut|🍪 cookie|🎂 birthday cake|🍰 cake shortcake|🧁 cupcake|🍫 chocolate|🍬 candy
🍭 lollipop|☕ coffee hot|🍵 tea|🧋 bubble tea boba|🥤 cup straw soda|🧃 juice box|🍺 beer|🍻 cheers beers
🥂 champagne toast|🍷 wine|🥃 whisky tumbler|🍸 cocktail martini|🍹 tropical drink|🧊 ice|🥄 spoon|🍽️ plate fork knife`,
  Activities: `
⚽ soccer football|🏀 basketball|🏈 american football|⚾ baseball|🎾 tennis|🏐 volleyball|🏓 ping pong|🏸 badminton
🥊 boxing glove|🏆 trophy win|🥇 gold medal first|🥈 silver medal second|🥉 bronze medal third|🏅 medal|🎯 bullseye target dart|🎳 bowling
🎮 video game controller|🕹️ joystick arcade|🎲 dice game|♟️ chess pawn|🧩 puzzle piece|🃏 joker card|🎰 slot machine|🎨 art palette
🎬 clapper movie film|🎤 microphone sing karaoke|🎧 headphones music|🎵 music note|🎶 notes music|🎸 guitar|🎹 piano keyboard|🥁 drum
🎉 party popper tada|🎊 confetti|🎈 balloon|🎁 gift present|🎄 christmas tree|🎃 jack o lantern pumpkin halloween|🎆 fireworks|🧨 firecracker
🏃 running|🚴 biking cycling|🏊 swimming|🧗 climbing|🏋️ weightlifting gym|🧘 yoga meditate|🏕️ camping|🏖️ beach`,
  Things: `
❤️ red heart love|🧡 orange heart|💛 yellow heart|💚 green heart|💙 blue heart|💜 purple heart|🖤 black heart|🤍 white heart
💔 broken heart|❤️‍🔥 heart on fire|💕 two hearts|💖 sparkling heart|💯 hundred 100 perfect|💢 anger|💥 boom collision|💫 dizzy star
💤 zzz sleep|💬 speech bubble|💭 thought bubble|🗯️ anger bubble|📷 camera photo|📸 camera flash|🎥 movie camera|📺 tv television
💻 laptop computer|🖥️ desktop computer|⌨️ keyboard|🖱️ mouse computer|📱 phone mobile|☎️ telephone|🔋 battery|🔌 plug
💡 bulb idea light|🔦 flashlight|🕯️ candle|📚 books|📖 book open|📝 memo note|✏️ pencil|📌 pin pushpin
📎 paperclip|✂️ scissors|🔒 lock|🔑 key|🔨 hammer|🛠️ tools|⚙️ gear settings|🧪 test tube
💊 pill|🩹 bandage|🧻 toilet paper|🛒 cart shopping|💰 money bag|💸 money wings|💳 credit card|📦 package box
✉️ envelope mail|📅 calendar|🗓️ calendar spiral|⏰ alarm clock|⌛ hourglass|🔔 bell notification|🔕 bell off mute|📣 megaphone
🚀 rocket launch ship|✈️ airplane|🚗 car|🚲 bicycle|🚂 train|🏠 house home|🏢 office building|🗺️ map`,
  Symbols: `
✅ check mark done yes|☑️ check box|✔️ check|❌ cross x no|❎ cross mark button|⭕ circle|🚫 prohibited no|⛔ no entry
❓ question|❔ white question|❗ exclamation|❕ white exclamation|‼️ double exclamation|⁉️ interrobang|⚠️ warning|🔞 eighteen
➕ plus|➖ minus|➗ divide|✖️ multiply|♾️ infinity|💲 dollar|🆗 ok button|🆕 new
🆒 cool button|🆙 up button|🆘 sos help|🔴 red circle|🟠 orange circle|🟡 yellow circle|🟢 green circle|🔵 blue circle
🟣 purple circle|⚫ black circle|⚪ white circle|🟥 red square|🟩 green square|🟦 blue square|🔺 red triangle up|🔻 red triangle down
⬆️ up arrow|⬇️ down arrow|⬅️ left arrow|➡️ right arrow|🔄 counterclockwise refresh|🔁 repeat|▶️ play|⏸️ pause
⏹️ stop|⏭️ next track|🔊 speaker loud|🔇 muted speaker|♻️ recycle|🏳️‍🌈 rainbow flag pride|🏁 checkered flag finish|🚩 red flag`,
};

export type Std = { ch: string; words: string[] };

/** Each tab's emoji, in order. */
export const SETS: Record<string, Std[]> = Object.fromEntries(
  Object.entries(RAW).map(([tab, s]) => [
    tab,
    s.trim().split(/\s*[|\n]\s*/).map((item) => {
      const [ch, ...words] = item.split(' ');
      return { ch, words };
    }),
  ]),
);

export const TABS = Object.keys(SETS);

/** Every standard emoji whose words match `query` (lower case, no colons): a word that starts with it, then the rest that
 * contain it. */
export function searchStd(query: string): string[] {
  if (!query) return [];
  const all = Object.values(SETS).flat();
  const starts = all.filter((e) => e.words.some((w) => w.startsWith(query)));
  const has = all.filter((e) => !starts.includes(e) && e.words.some((w) => w.includes(query)));
  return [...starts, ...has].map((e) => e.ch);
}
