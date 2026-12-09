-- | Root-cycle bounds for an interface comparison. A Root cycle starts at its cyclic post (0x3b4b from
-- sender 47); each side counts the cycles from its own start, so two sides whose Root runs at a
-- different phase against the board clock are paired cycle for cycle.
module Replacement.Saclac.RootCycles
  ( cyclesBy
  , completedCycles
  , startedCycles
  , quietBefore
  , pairedAtEnd
  , wholeCycles
  , fromCycle
  ) where

-- | The cycles a side started at or before instruction @reached@: its cyclic posts up to there.
cyclesBy :: (a -> Bool) -> (a -> Integer) -> Integer -> [a] -> Int
cyclesBy isPost at reached = length . filter isPost . takeWhile ((<= reached) . at)

-- | The cycles a side completed in its stream: each post after its first closes the cycle before
-- it, so the cycle still running where the stream stops is not counted.
completedCycles :: (a -> Bool) -> [a] -> Int
completedCycles isPost rows = max 0 (length (filter isPost rows) - 1)

-- | The cycles a side started in its stream: its cyclic posts.
startedCycles :: (a -> Bool) -> [a] -> Int
startedCycles isPost = length . filter isPost

-- | Whether a side's rows all lie at least @margin@ instructions before its @end@.
quietBefore :: (a -> Integer) -> Integer -> Integer -> [a] -> Bool
quietBefore at margin end = all ((<= end - margin) . at)

-- | Sides stopped at a shared end, the first being stock: the cycles stock completed, which every
-- side keeps. @Left (index, completed)@ names the first other side (1-based) that completed fewer.
pairedAtEnd :: (a -> Bool) -> [[a]] -> Either (Int, Int) Int
pairedAtEnd _ [] = Right 0
pairedAtEnd isPost (stock : others) =
  case [(index, completed) | (index, side) <- zip [1 ..] others, let completed = completedCycles isPost side, completed < cycles] of
    short : _ -> Left short
    [] -> Right cycles
  where cycles = completedCycles isPost stock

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
