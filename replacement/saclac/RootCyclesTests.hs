module Main (main) where

import Control.Monad (unless)
import Replacement.Saclac.RootCycles (cyclesBy, fromCycle, wholeCycles)
import System.Exit (exitFailure)

-- | A row: its instruction and its name; "post" starts a Root cycle.
type Row = (Integer, String)

isPost :: Row -> Bool
isPost = (== "post") . snd

names :: [Row] -> [String]
names = map snd

check :: String -> Bool -> IO Bool
check label ok = do
  unless ok (putStrLn ("FAIL: " ++ label))
  pure ok

main :: IO ()
main = do
  -- The menu route: a stock sender's message follows the UI change in the same Root cycle. The
  -- census poll observes the menu after it in stock and before it in the candidate.
  let stock = [(10, "post"), (20, "wake"), (30, "post"), (35, "message"), (36, "store"), (50, "post"), (60, "wake")]
      candidate = [(12, "post"), (22, "wake"), (40, "post"), (52, "message"), (53, "store"), (70, "post"), (80, "wake")]
      stockReached = 40
      candidateReached = 45
      cycles = cyclesBy isPost fst stockReached stock
  results <- sequence
    [ check "stock started two cycles by its milestone" (cycles == 2)
    , check "the instruction cut splits the cycle" (names (takeWhile ((<= candidateReached) . fst) candidate) == ["post", "wake", "post"])
    , check "whole cycles keep the message on both sides"
        (names (wholeCycles isPost cycles stock) == names (wholeCycles isPost cycles candidate))
    , check "whole cycles end before the third post" (names (wholeCycles isPost cycles stock) == ["post", "wake", "post", "message", "store"])
    -- A candidate one cycle behind is still cut after the same number of cycles, past its own milestone.
    , check "a lagging side is paired by cycle" (names (wholeCycles isPost 3 candidate) == names (wholeCycles isPost 3 stock))
    , check "a side without the cycles keeps every row" (wholeCycles isPost 9 stock == stock)
    , check "cycle zero keeps no rows" (null (wholeCycles isPost 0 stock))
    , check "from cycle zero keeps every row" (fromCycle isPost 0 stock == stock)
    , check "from cycle two starts at its post" (names (fromCycle isPost 2 stock) == ["post", "message", "store", "post", "wake"])
    , check "from a cycle the side never starts keeps nothing" (null (fromCycle isPost 4 stock))
    ]
  unless (and results) exitFailure
