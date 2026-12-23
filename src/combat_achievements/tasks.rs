//! The combat achievement task catalogue: which game task IDs exist in which
//! tier. Data only; see [`super`] for what it is used for.
//!
//! # Provenance
//!
//! Each list holds the game task IDs of one tier, ascending. A game task ID is
//! the number of the bit in the `CA_TASK_COMPLETED_*` varps that records the
//! task as complete (`ID / 32` selects the varp, `ID % 32` the bit), which is
//! what OSRS Data Sync's `progress.json` lists in `ca`. It is neither the
//! task's position in a tier's list nor its position on the Wiki.
//!
//! The lists were extracted on 2026-12-23 from two independent community
//! datasets that were compared task by task. They agree on all 655 IDs (0 to
//! 654), names and tiers, and every ID of the third dataset's 625-task account
//! export is present with the same name and tier:
//!
//! - `wouterrutgers/gim-hub.com`, `resources/assets/data/combat_achievements.json`
//!   at commit `9585f7ecf1640bc780e965aecb2d92ffcaf9a859`
//! - `realkadera/OpenScim`, `tools/combat-achievements/tasks.json` at commit
//!   `48cdb9f468ca47b27ee47ca1572c6ae0ac8b7cf4`
//! - `btwinnn/Chunkblazer`, `CA_Struct_IDs/CA_Struct_IDs.json` at commit
//!   `28487a86bdf706ac9e864e1d7574f5b6a7093391`
//!
//! Only IDs and tiers are kept, not names or descriptions. They are game
//! facts, but this is not an official dataset and has not been compared with
//! the game's own data here; the maintainer's smoke test in
//! `docs/local-exports.md` checks it against the in-game journal. The game
//! adds tasks over time. An ID above these lists is reported as unresolved by
//! the tool rather than guessed.

/// Task IDs of the easy tier (41 tasks).
pub(super) const EASY: &[u16] = &[
    0, 24, 28, 32, 33, 35, 37, 39, 40, 41, 76, 80, 120, 121, 122, 129, 131, 134, 162, 174, 175,
    177, 206, 279, 281, 282, 285, 287, 353, 356, 357, 360, 398, 521, 523, 591, 594, 597, 625, 630,
    632,
];

/// Task IDs of the medium tier (64 tasks).
pub(super) const MEDIUM: &[u16] = &[
    25, 26, 27, 34, 36, 38, 44, 46, 48, 61, 63, 70, 72, 73, 77, 78, 79, 97, 130, 132, 133, 163,
    164, 165, 166, 173, 178, 182, 197, 201, 204, 207, 210, 223, 233, 280, 283, 284, 354, 359, 399,
    522, 524, 525, 528, 529, 534, 535, 568, 574, 579, 584, 589, 590, 598, 626, 627, 628, 633, 635,
    646, 651, 652, 653,
];

/// Task IDs of the hard tier (89 tasks).
pub(super) const HARD: &[u16] = &[
    1, 3, 5, 7, 9, 12, 16, 18, 20, 29, 30, 42, 45, 57, 59, 60, 62, 64, 71, 82, 84, 85, 86, 87, 88,
    123, 124, 125, 157, 159, 167, 168, 169, 170, 179, 181, 183, 198, 202, 208, 209, 211, 213, 218,
    220, 221, 224, 234, 264, 266, 286, 332, 334, 335, 339, 355, 358, 397, 461, 462, 464, 465, 478,
    526, 530, 531, 532, 533, 536, 537, 569, 572, 575, 580, 581, 583, 586, 587, 588, 592, 593, 595,
    629, 631, 636, 637, 647, 648, 650,
];

/// Task IDs of the elite tier (166 tasks).
pub(super) const ELITE: &[u16] = &[
    2, 4, 6, 8, 10, 17, 19, 31, 43, 47, 49, 51, 54, 55, 56, 58, 65, 67, 68, 69, 74, 75, 81, 83, 89,
    90, 92, 95, 98, 101, 109, 111, 114, 115, 116, 119, 126, 127, 135, 147, 149, 153, 158, 160, 161,
    171, 176, 180, 184, 187, 189, 191, 194, 199, 200, 203, 205, 212, 216, 219, 222, 225, 227, 228,
    230, 235, 236, 237, 261, 262, 263, 265, 267, 268, 271, 273, 292, 299, 302, 303, 307, 308, 311,
    312, 314, 316, 320, 321, 328, 329, 330, 331, 333, 336, 337, 341, 361, 364, 367, 386, 387, 388,
    389, 390, 391, 392, 393, 394, 395, 400, 410, 412, 425, 430, 431, 432, 435, 438, 449, 451, 452,
    458, 463, 468, 469, 473, 475, 479, 482, 485, 488, 494, 497, 501, 503, 506, 512, 515, 527, 542,
    545, 548, 551, 552, 553, 555, 556, 558, 564, 570, 571, 576, 582, 585, 596, 599, 601, 607, 610,
    613, 621, 634, 638, 641, 649, 654,
];

/// Task IDs of the master tier (173 tasks).
pub(super) const MASTER: &[u16] = &[
    11, 13, 50, 52, 53, 66, 91, 93, 96, 99, 102, 103, 105, 107, 110, 112, 113, 117, 128, 136, 137,
    138, 139, 140, 141, 142, 144, 146, 148, 150, 152, 155, 172, 185, 188, 192, 195, 215, 226, 229,
    231, 238, 240, 241, 242, 244, 245, 246, 247, 248, 249, 250, 251, 253, 255, 257, 259, 269, 270,
    272, 276, 278, 288, 290, 291, 293, 295, 297, 300, 304, 305, 306, 309, 310, 313, 315, 317, 318,
    319, 322, 324, 326, 346, 362, 365, 368, 369, 371, 381, 396, 401, 404, 406, 407, 408, 411, 413,
    414, 415, 416, 420, 421, 424, 426, 427, 428, 429, 433, 436, 439, 441, 442, 444, 447, 453, 455,
    456, 457, 459, 460, 466, 467, 470, 472, 474, 476, 480, 481, 483, 486, 489, 491, 493, 495, 498,
    500, 504, 507, 509, 510, 513, 516, 518, 519, 538, 540, 544, 546, 549, 554, 557, 559, 561, 563,
    566, 567, 573, 577, 600, 602, 604, 605, 606, 611, 614, 615, 620, 622, 639, 642, 643, 644, 645,
];

/// Task IDs of the grandmaster tier (122 tasks).
pub(super) const GRANDMASTER: &[u16] = &[
    14, 15, 21, 22, 23, 94, 100, 104, 106, 108, 118, 143, 145, 151, 154, 156, 186, 190, 193, 196,
    214, 217, 232, 239, 243, 252, 254, 256, 258, 260, 274, 275, 277, 289, 294, 296, 298, 301, 323,
    325, 327, 338, 340, 342, 343, 344, 345, 347, 348, 349, 350, 351, 352, 363, 366, 370, 372, 373,
    374, 375, 376, 377, 378, 379, 380, 382, 383, 384, 385, 402, 403, 405, 409, 417, 418, 419, 422,
    423, 434, 437, 440, 443, 445, 446, 448, 450, 454, 471, 477, 484, 487, 490, 492, 496, 499, 502,
    505, 508, 511, 514, 517, 520, 539, 541, 543, 547, 550, 560, 562, 565, 578, 603, 608, 609, 612,
    616, 617, 618, 619, 623, 624, 640,
];
