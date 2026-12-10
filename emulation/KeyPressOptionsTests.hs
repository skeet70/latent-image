module Main (main) where

import Control.Monad (unless)
import Emulation.KeyPressOptions
import System.Exit (exitFailure)

check :: String -> Bool -> IO Bool
check name ok = do
  unless ok (putStrLn ("FAIL " ++ name))
  pure ok

main :: IO ()
main = do
  let base = ["--installed-nand", "n.nand.gz", "--receipt-output", "r", "--fresh-boot", "--committed-nand", "--sd-ram-image", "ffboot.bin"]
      parsed arguments = either (const Nothing) Just (parseOptions arguments)
  results <- sequence
    [ check "the canonical run document and no card by default"
        ((bridgeInputArguments "canonical.json" <$> parsed base) == Just ["--run", "canonical.json"])
    , check "a scenario run document and its card reach the bridge"
        ((bridgeInputArguments "canonical.json" <$> parsed (base ++ ["--fujimod-run-document", "v3/run.json", "--sd-card-image", "card.img"]))
          == Just ["--run", "v3/run.json", "--sd-card-image", "card.img"])
    , check "the scenario options keep the SD image and committed NAND"
        (fmap (\o -> (optSdRamImage o, optCommitted o, optFresh o)) (parsed (base ++ ["--fujimod-run-document", "v3/run.json"]))
          == Just (Just "ffboot.bin", True, True))
    , check "a run document without its value is refused" (parsed (base ++ ["--fujimod-run-document"]) == Nothing)
    , check "a repeated run document is refused"
        (parsed (base ++ ["--fujimod-run-document", "a.json", "--fujimod-run-document", "b.json"]) == Nothing)
    , check "a repeated card is refused" (parsed (base ++ ["--sd-card-image", "a.img", "--sd-card-image", "b.img"]) == Nothing)
    , check "excluded controls are kept in order"
        (fmap optExclude (parsed (base ++ ["--exclude", "q", "--exclude", "fn"])) == Just ["q", "fn"])
    , check "a control excluded twice is refused" (parsed (base ++ ["--exclude", "q", "--exclude", "q"]) == Nothing)
    ]
  unless (and results) exitFailure
  putStrLn "key-press options: all checks passed"
