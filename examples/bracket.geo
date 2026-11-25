// Generates examples/bracket.step: an L-bracket with a bolt hole and a fillet.
SetFactory("OpenCASCADE");
Box(1) = {0, 0, 0, 80, 30, 8};
Box(2) = {0, 0, 0, 8, 30, 60};
BooleanUnion(3) = { Volume{1}; Delete; }{ Volume{2}; Delete; };
Cylinder(4) = {55, 15, -1, 0, 0, 10, 5};
Cylinder(5) = {-1, 15, 40, 10, 0, 0, 4};
BooleanDifference(6) = { Volume{3}; Delete; }{ Volume{4,5}; Delete; };
// Fillet the inside corner where the base meets the flange (the line x = 8, z = 8).
inner() = Curve In BoundingBox{7.9, -1, 7.9, 8.1, 31, 8.1};
Fillet{6}{ inner() }{ 6 }
Save "bracket.step";
