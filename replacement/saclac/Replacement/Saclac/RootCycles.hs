-- | Root-cycle bounds for an interface comparison. A Root cycle starts at its cyclic post (0x3b4b from
-- sender 47); each side counts the cycles from its own start, so two sides whose Root runs at a
-- different phase against the board clock are paired cycle for cycle.
module Replacement.Saclac.RootCycles
  ( cyclesBy
  , wholeCycles
  , fromCycle
  ) where

-- | The cycles a side started at or before instruction @reached@: its cyclic posts up to there.
cyclesBy :: (a -> Bool) -> (a -> Integer) -> Integer -> [a] -> Int
cyclesBy isPost at reached = length . filter isPost . takeWhile ((<= reached) . at)

-- | A side's rows before the post that would start its cycle after the first @cycles@.
wholeCycles :: (a -> Bool) -> Int -> [a] -> [a]
wholeCycles isPost cycles = go 0
  where
    go _ [] = []
    go started (row : rest)
      | isPost row = if started == cycles then [] else row : go (started + 1) rest
      | otherwise = row : go started rest

-- | A side's rows from its @first@-th post on (1 is the first post); 0 keeps every row.
fromCycle :: (a -> Bool) -> Int -> [a] -> [a]
fromCycle _ 0 rows = rows
fromCycle isPost first rows = go 0 rows
  where
    go _ [] = []
    go started (row : rest)
      | isPost row, started + 1 == first = row : rest
      | isPost row = go (started + 1) rest
      | otherwise = go started rest
