module Main (main) where

import Control.Monad (unless)
import Replacement.Saclac.RootCycles (completedCycles, cyclesBy, fromCycle, pairedAtEnd, quietBefore, startedCycles, wholeCycles)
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
      ahead = candidate ++ [(90, "post"), (95, "wake")]
      short = [(12, "post"), (22, "wake"), (40, "post"), (52, "message")]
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
    -- A shared window end: stock completed two cycles (its third is cut by the end), the side ahead
    -- three; both keep stock's two, so from the second each keeps one.
    , check "the cycle running at the end is not completed" (completedCycles isPost stock == 2)
    , check "the end pairs on stock's completed cycles" (pairedAtEnd isPost [stock, ahead, stock] == Right 2)
    , check "each side keeps the same number of whole cycles"
        (map (length . filter isPost . fromCycle isPost 2 . wholeCycles isPost 2) [stock, ahead] == [1, 1])
    , check "a side that completed fewer cycles refuses" (pairedAtEnd isPost [stock, stock, short] == Left (2, 1))
    -- To the end: a side whose Root stopped (its last row at 60) is quiet before an end at 100 with
    -- a margin of 40 but not of 41; a side that started two cycles cannot start from its third.
    , check "a side quiet for the margin before its end is admitted" (quietBefore fst 40 100 stock)
    , check "a row inside the margin refuses" (not (quietBefore fst 41 100 stock))
    , check "the start cycle needs that many posts" (startedCycles isPost short == 2 && startedCycles isPost stock == 3)
    , check "to the end keeps the stopped side's tail after its last post"
        (names (fromCycle isPost 3 stock) == ["post", "wake"])
    ]
  unless (and results) exitFailure
