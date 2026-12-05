module Main (main) where

import Control.Monad (unless)
import Data.List (isInfixOf)
import Data.Word (Word32)
import Replacement.Saclac.Task43Transfers
import System.Exit (exitFailure)

code :: [Word32] -> Code
code = codeFrom 0 . zip [0, 4 ..]

noLiterals :: Word32 -> Maybe Word32
noLiterals = const Nothing

check :: String -> Bool -> IO Bool
check name passed = do
  unless passed (putStrLn ("FAIL " ++ name))
  pure passed

main :: IO ()
main = do
  results <- sequence
    [ check "a loop that changes the transfer register leaves the site untraceable" $
        produce noLiterals (code [0xe3a04a01, 0xe2844010, 0xe3550000, 0x1afffffc, 0xe12fff14]) 0x10 4 == Nothing
    , check "a loop that leaves the transfer register unchanged keeps its value" $
        produce noLiterals (code [0xe3a04a01, 0xe2855001, 0xe3550000, 0x1afffffc, 0xe12fff14]) 0x10 4 == Just [Produced 0x1000 Nothing]
    , check "a flag-setting conditional write is split on the flags before it" $
        maybe False (elem 0x100 . map producedValue)
          (produce noLiterals (code [0xe3a01001, 0xe3500000, 0x12511001, 0x02811c01, 0xe12fff11]) 0x10 1)
    , check "a data-processing write to PC and a PC-relative PC load are computed branches; returns are not" $
        computedBranches (code [0xe08ff100, 0xe79ff100, 0xe8bd8010, 0xe12fff1e]) == [0x0, 0x4]
    , check "a join from which the code does not run straight to the site is refused" $
        either ("does not run straight to the site" `isInfixOf`) (const False)
          (joinPoint (code [0xe3500000, 0x0a000001, 0xe3a01001, 0xe3a01002, 0xe12fff1e, 0xe12fff11]) 0x14)
    , check "a join where two paths meet at the site is the site" $
        joinPoint (code [0xe3500000, 0x0a000001, 0xe3a01001, 0xe3a01002, 0xe12fff1e, 0xe12fff11]) 0x10 == Right 0x10
    ]
  unless (and results) exitFailure
